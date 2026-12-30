//! A boot that starts nothing by itself.
//!
//! A normal boot picks work back up: turns the last engine cut off, waits for
//! a usage limit, retries, messages scheduled for later, goals, automations
//! and watchers, the Hive. Three boots must not:
//!
//! - the data directory is a copy, or was moved ([`crate::installation`]);
//! - the person asked for it, with `--no-resume`, [`ENV`], or “Restart
//!   without resuming” in the app;
//! - they came back to Local from the synced workspace
//!   ([`crate::workspace_choice`]).
//!
//! The app's choices are kept in `{data_dir}/boot-hold.json` ([`keep`]), so
//! they hold however the engine is started, a service manager included, and
//! over every restart until the release. The one Local came with is Local's
//! alone: a synced boot doesn't look at it.
//!
//! Such a boot shows its cut-off sessions as interrupted and leaves the rest
//! where it is. What the person starts works as always, and wakes its
//! session: that session's own goal, retries and side chats go on
//! ([`BootHold::holds`]). Everything else waits for [`BootHold::release`]:
//! “This is my Halterio now”, or “Start waiting work”. A release starts the
//! loops; turns already closed as interrupted stay that way.
//!
//! The device's identity is in the data directory, so a copy has the
//! original's. A copy in the synced workspace therefore also hears what is
//! sent to the original, and runs none of it while it is held
//! ([`BootHold::leaves`]). Nothing here tells the two apart to other devices.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use halterio_proto::WorkspaceScope;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

/// Open without resuming, when set to anything but `0`. Read by the app,
/// `halterio headless` and the background engine, which the app passes it on
/// to.
pub const ENV: &str = "HALTERIO_NO_RESUME";

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Why nothing starts by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HoldReason {
    /// The data directory is a copy, or was moved.
    Copy,
    /// `--no-resume`, or “Restart without resuming”.
    Asked,
    /// “Open Local” from the synced workspace.
    Local,
}

// ── asked for, in this process ──────────────────────────────────────────────

/// Whether this process was asked, by data directory: an engine it embeds
/// reads it, and [`crate::managed::launch`] hands it to the one it starts.
/// `false` is an answer too: released, so the environment no longer counts.
fn asks() -> &'static Mutex<HashMap<PathBuf, bool>> {
    static ASKS: OnceLock<Mutex<HashMap<PathBuf, bool>>> = OnceLock::new();
    ASKS.get_or_init(Mutex::default)
}

/// `--no-resume`: every engine this process starts on `data_dir` starts held,
/// until [`forget_ask`].
pub fn ask(data_dir: &Path) {
    lock(asks()).insert(data_dir.to_path_buf(), true);
}

/// Engines started on `data_dir` from now on start their work as usual.
pub fn forget_ask(data_dir: &Path) {
    lock(asks()).insert(data_dir.to_path_buf(), false);
}

/// Whether engines started on `data_dir` are asked, here or by [`ENV`].
pub fn asked(data_dir: &Path) -> bool {
    lock(asks())
        .get(data_dir)
        .copied()
        .unwrap_or_else(|| from_env(std::env::var(ENV).ok().as_deref()))
}

fn from_env(value: Option<&str>) -> bool {
    !matches!(value.map(str::trim), None | Some("" | "0" | "false"))
}

/// Give a command that runs an engine on `data_dir` what this process was
/// asked, and nothing when it wasn't (or no longer is).
pub fn pass_on(command: &mut std::process::Command, data_dir: &Path) {
    if asked(data_dir) {
        command.env(ENV, "1");
    } else {
        command.env_remove(ENV);
    }
}

// ── asked for, on disk ──────────────────────────────────────────────────────

const FILE: &str = "boot-hold.json";

#[derive(Serialize, Deserialize)]
struct Kept {
    reason: HoldReason,
}

/// Every engine start on `data_dir` is held for `reason`, until a release or
/// [`let_go`].
pub fn keep(data_dir: &Path, reason: HoldReason) -> std::io::Result<()> {
    let bytes = serde_json::to_vec_pretty(&Kept { reason })?;
    halterio_rpc::private_fs::write_private_atomic(&data_dir.join(FILE), &bytes)
}

/// The hold the next engine start on `data_dir` finds on disk.
pub fn kept(data_dir: &Path) -> Option<HoldReason> {
    let bytes = std::fs::read(data_dir.join(FILE)).ok()?;
    serde_json::from_slice::<Kept>(&bytes)
        .ok()
        .map(|kept| kept.reason)
}

/// [`kept`], for a start in `scope`.
pub fn kept_for(data_dir: &Path, scope: WorkspaceScope) -> Option<HoldReason> {
    kept(data_dir).filter(|reason| *reason != HoldReason::Local || scope == WorkspaceScope::Local)
}

/// End [`keep`]; fine when there was none.
pub fn let_go(data_dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(data_dir.join(FILE)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// [`let_go`] of a [`HoldReason::Local`]: the synced workspace opens.
pub(crate) fn leave_local(data_dir: &Path) -> std::io::Result<()> {
    if kept(data_dir) == Some(HoldReason::Local) {
        let_go(data_dir)?;
    }
    Ok(())
}

// ── one boot ────────────────────────────────────────────────────────────────

/// A session a boot picked back up, or didn't.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BootSession {
    pub chat_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// What this boot did about unfinished work (`BootStatus`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BootStatus {
    /// Nothing starts by itself, and why.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub held: Option<HoldReason>,
    /// The turns this boot picked back up, until somebody has seen it said.
    pub resumed: Vec<BootSession>,
    /// The turns this boot would have picked back up and left interrupted.
    pub interrupted: Vec<BootSession>,
}

/// `BootAct`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BootAction {
    /// “This is my Halterio now” for a copy, “Start waiting work” otherwise.
    Release,
    /// The resumed sessions were seen.
    Seen,
}

#[derive(Debug, Deserialize)]
pub struct BootActParams {
    pub action: BootAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Held,
    Open,
    Closed,
}

#[derive(Clone)]
pub struct BootHold {
    inner: Arc<Inner>,
}

struct Inner {
    reason: Option<HoldReason>,
    data_dir: PathBuf,
    /// Epoch millis: what was sent before is not this boot's to start.
    since: i64,
    state: watch::Sender<State>,
    /// Sessions the person started something in since the boot.
    awake: Mutex<HashSet<String>>,
    /// Commands and queue rows sent through this engine since the boot.
    sent_here: Mutex<HashSet<String>>,
    resumed: Mutex<Vec<BootSession>>,
    interrupted: Mutex<Vec<BootSession>>,
}

impl BootHold {
    /// What a boot of `data_dir` in `scope` is, asking its installation
    /// record. Never held
    /// on a Cloud machine: the edge moves its disk about, and nobody sits
    /// there to say it is theirs.
    pub fn at_boot(data_dir: &Path, scope: WorkspaceScope) -> Self {
        let ours_to_move = crate::runner::session().is_some()
            || crate::runner::is_cloud_platform()
            || crate::computer_vault::load(data_dir).is_some();
        let reason = if ours_to_move {
            None
        } else if crate::installation::check(data_dir) == crate::installation::Standing::Elsewhere {
            Some(HoldReason::Copy)
        } else {
            kept_for(data_dir, scope).or_else(|| asked(data_dir).then_some(HoldReason::Asked))
        };
        if let Some(reason) = reason {
            tracing::warn!(?reason, "this boot starts nothing by itself");
        }
        Self::new(data_dir, reason)
    }

    pub fn new(data_dir: &Path, reason: Option<HoldReason>) -> Self {
        Self {
            inner: Arc::new(Inner {
                reason,
                data_dir: data_dir.to_path_buf(),
                since: crate::now_ms(),
                state: watch::channel(match reason {
                    Some(_) => State::Held,
                    None => State::Open,
                })
                .0,
                awake: Mutex::default(),
                sent_here: Mutex::default(),
                resumed: Mutex::default(),
                interrupted: Mutex::default(),
            }),
        }
    }

    /// A boot that starts its work as usual.
    pub fn none() -> Self {
        Self::new(Path::new(""), None)
    }

    /// Whether this boot still starts nothing by itself.
    pub fn held(&self) -> bool {
        *self.inner.state.borrow() != State::Open
    }

    fn copy(&self) -> bool {
        self.inner.reason == Some(HoldReason::Copy)
    }

    /// Whether `chat_id`'s own waiting work (a limit's resend, a retry, its
    /// goal, its side chats' reports) stays put: the boot is held and nobody
    /// has started anything in it since.
    pub fn holds(&self, chat_id: &str) -> bool {
        self.held() && !lock(&self.inner.awake).contains(chat_id)
    }

    /// Whether something was started in `chat_id` while the boot was held.
    pub fn woken(&self, chat_id: &str) -> bool {
        lock(&self.inner.awake).contains(chat_id)
    }

    /// A turn starts in `chat_id`. On a held boot that is the person's doing,
    /// or an agent's they started.
    pub fn wake(&self, chat_id: &str) {
        if self.held() {
            lock(&self.inner.awake).insert(chat_id.to_owned());
        }
    }

    /// A command or queue row sent through this engine.
    pub fn sent_here(&self, id: &str) {
        if self.held() {
            lock(&self.inner.sent_here).insert(id.to_owned());
        }
    }

    /// Whether a message sent at `at` stays unsent: it waited from before
    /// this boot, or it reached a copy from outside, where the original gets
    /// it too.
    pub fn leaves(&self, id: &str, at: i64) -> bool {
        self.held()
            && (self.copy() || at < self.inner.since)
            && !lock(&self.inner.sent_here).contains(id)
    }

    /// [`Self::leaves`], for a command: a Stop or an answer that waited does
    /// no harm on a held boot, but in a copy even that is the original's to
    /// carry out. Done here first, it would read as done, and never reach it.
    pub fn leaves_command(&self, id: &str, at: i64, prompt: bool) -> bool {
        (prompt || self.copy()) && self.leaves(id, at)
    }

    /// [`Self::leaves`], for a queue row the person let go again (the queue
    /// isn't `paused`): only what a copy heard from outside stays.
    pub fn leaves_row(&self, id: &str, at: i64, paused: bool) -> bool {
        self.leaves(id, at) && (paused || at >= self.inner.since)
    }

    /// Run `start` now, or once released. Never, when the engine goes down
    /// first ([`Self::close`]).
    pub fn when_released(&self, start: impl FnOnce() + Send + 'static) {
        if !self.held() {
            start();
            return;
        }
        let mut state = self.inner.state.subscribe();
        tokio::spawn(async move {
            let open = state
                .wait_for(|state| *state != State::Held)
                .await
                .is_ok_and(|state| *state == State::Open);
            if open {
                start();
            }
        });
    }

    /// The engine is going down: what still waits never starts.
    pub fn close(&self) {
        self.inner.state.send_if_modified(|state| {
            let held = *state == State::Held;
            if held {
                *state = State::Closed;
            }
            held
        });
    }

    /// Start waiting work. A copy becomes this computer's own first, so its
    /// next boot is an ordinary one; that failing fails this.
    pub fn release(&self) -> std::io::Result<()> {
        if self.copy() {
            crate::installation::adopt(&self.inner.data_dir)?;
        }
        let_go(&self.inner.data_dir)?;
        forget_ask(&self.inner.data_dir);
        self.inner.state.send_replace(State::Open);
        Ok(())
    }

    pub(crate) fn note_resumed(&self, chat_id: &str) {
        lock(&self.inner.resumed).push(BootSession {
            chat_id: chat_id.to_owned(),
            title: None,
        });
    }

    pub(crate) fn note_interrupted(&self, chat_id: &str) {
        lock(&self.inner.interrupted).push(BootSession {
            chat_id: chat_id.to_owned(),
            title: None,
        });
    }

    pub fn seen(&self) {
        lock(&self.inner.resumed).clear();
    }

    pub fn status(&self, title: impl Fn(&str) -> Option<String>) -> BootStatus {
        let titled = |sessions: &Mutex<Vec<BootSession>>| {
            lock(sessions)
                .iter()
                .map(|session| BootSession {
                    title: title(&session.chat_id),
                    ..session.clone()
                })
                .collect()
        };
        BootStatus {
            held: self.inner.reason.filter(|_| self.held()),
            resumed: titled(&self.inner.resumed),
            interrupted: titled(&self.inner.interrupted),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_environment_asks_and_a_release_ends_it() {
        assert!(!from_env(None) && !from_env(Some("0")) && !from_env(Some("")));
        assert!(from_env(Some("1")));

        let dir = tempfile::tempdir().unwrap();
        let env = |dir: &Path| {
            let mut command = std::process::Command::new("engine");
            pass_on(&mut command, dir);
            command
                .get_envs()
                .find(|(key, _)| *key == ENV)
                .map(|(_, value)| value.map(|v| v.to_string_lossy().into_owned()))
        };
        ask(dir.path());
        assert_eq!(env(dir.path()), Some(Some("1".into())));
        let hold = BootHold::at_boot(dir.path(), WorkspaceScope::Synced);
        assert!(hold.held());
        hold.release().unwrap();
        assert!(!hold.held());
        // Removed, not left out: the parent's own environment may have it.
        assert_eq!(env(dir.path()), Some(None));
    }

    #[test]
    fn a_kept_hold_lasts_over_restarts_until_the_release() {
        let dir = tempfile::tempdir().unwrap();
        keep(dir.path(), HoldReason::Local).unwrap();
        let boot = |scope| BootHold::at_boot(dir.path(), scope);
        assert!(boot(WorkspaceScope::Local).held());
        // The synced workspace's own work is not what was left waiting.
        assert!(!boot(WorkspaceScope::Synced).held());
        let hold = boot(WorkspaceScope::Local);
        assert_eq!(hold.status(|_| None).held, Some(HoldReason::Local));
        hold.release().unwrap();
        assert!(!boot(WorkspaceScope::Local).held());
        // Opening the synced workspace ends only the hold Local came with.
        keep(dir.path(), HoldReason::Asked).unwrap();
        leave_local(dir.path()).unwrap();
        assert!(boot(WorkspaceScope::Synced).held());
    }

    #[test]
    fn a_session_the_person_wakes_goes_on_by_itself() {
        let hold = BootHold::new(Path::new("/x"), Some(HoldReason::Asked));
        assert!(hold.holds("a") && hold.holds("b"));
        hold.wake("a");
        assert!(!hold.holds("a") && hold.holds("b"));
        let normal = BootHold::new(Path::new("/x"), None);
        assert!(!normal.holds("a"));
    }

    #[test]
    fn what_was_sent_before_the_boot_stays_and_a_copy_hears_nobody_else() {
        let asked = BootHold::new(Path::new("/x"), Some(HoldReason::Asked));
        let since = asked.inner.since;
        assert!(asked.leaves("old", since - 1));
        assert!(!asked.leaves("phone", since + 1));
        // The person let the queue go: its old rows may.
        assert!(!asked.leaves_row("old", since - 1, false));
        assert!(asked.leaves_row("due", since - 1, true));

        let copy = BootHold::new(Path::new("/x"), Some(HoldReason::Copy));
        assert!(copy.leaves("phone", since + 1_000));
        copy.sent_here("mine");
        assert!(!copy.leaves("mine", since + 1_000));
        // A Stop from a phone is the original's too.
        assert!(copy.leaves_command("stop", since + 1_000, false));
        assert!(!asked.leaves_command("stop", since - 1, false));
        assert!(asked.leaves_command("old", since - 1, true));
        assert!(copy.leaves_row("phone", since + 1_000, false));
        assert!(!copy.leaves_row("old", since - 1_000, false));
    }

    #[tokio::test]
    async fn waiting_work_starts_on_release_and_never_after_a_close() {
        let started = Arc::new(Mutex::new(Vec::new()));
        let run = |hold: &BootHold, name: &'static str| {
            let started = started.clone();
            hold.when_released(move || lock(&started).push(name));
        };
        run(&BootHold::new(Path::new("/x"), None), "normal");
        assert_eq!(*lock(&started), ["normal"], "at once");

        let released = BootHold::new(Path::new("/x"), Some(HoldReason::Asked));
        run(&released, "released");
        let closed = BootHold::new(Path::new("/x"), Some(HoldReason::Asked));
        run(&closed, "closed");
        tokio::task::yield_now().await;
        assert_eq!(*lock(&started), ["normal"]);
        released.release().unwrap();
        closed.close();
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        assert_eq!(*lock(&started), ["normal", "released"]);
        assert!(closed.held(), "closing starts nothing");
    }
}
