//! IM2: keep this computer awake while agents work (docs/IMPROVEMENTS.md).
//!
//! Settings → General → Power picks one of three modes, stored with the
//! engine (`keep-awake.json` in its data folder) because the engine runs the
//! agents and outlives the window:
//!
//! - **Off** (the default): nothing is held.
//! - **While agents work**: held while any session on this engine has a turn
//!   running, whoever started it (this app, a phone, another device, an
//!   automation). A session waiting on an approval or a question, a waiting
//!   usage-limit resume and an automation that is only scheduled don't count.
//!   The hold outlasts the last turn by [`RELEASE_DELAY`], so it doesn't flap
//!   between one turn and the next.
//! - **Always**: held while the engine runs.
//!
//! Only idle system sleep is prevented: the display may still sleep, and a
//! closed laptop lid still puts the computer to sleep. The OS hold itself is
//! in [`sys`]: an IOKit assertion on macOS, `SetThreadExecutionState` on
//! Windows, a systemd-logind inhibitor on Linux. It lives on one thread of its
//! own (Windows' state is per thread), and failing to take it is logged, never
//! fatal. Cloud machines don't offer the setting, so their idle stop is
//! untouched.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use halterio_proto::{Session, SessionStatus};
use halterio_rpc::{RpcError, RpcReply};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use tokio::sync::watch;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::EngineError;

mod sys;

/// How long the hold outlasts the last running turn.
pub const RELEASE_DELAY: Duration = Duration::from_secs(45);

/// `GetKeepAwake`.
pub const GET_METHOD: &str = halterio_rpc::methods::GET_KEEP_AWAKE;
/// `SetKeepAwake`.
pub const SET_METHOD: &str = halterio_rpc::methods::SET_KEEP_AWAKE;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KeepAwakeMode {
    #[default]
    Off,
    /// While a turn runs on this engine, and [`RELEASE_DELAY`] after.
    WhileWorking,
    Always,
}

impl KeepAwakeMode {
    pub const ALL: [Self; 3] = [Self::Off, Self::WhileWorking, Self::Always];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::WhileWorking => "While agents work",
            Self::Always => "Always",
        }
    }
}

/// `GetKeepAwake` / `SetKeepAwake` reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeepAwakeStatus {
    pub mode: KeepAwakeMode,
    /// False on Cloud machines and on systems without a sleep hold.
    pub supported: bool,
    /// Whether the engine asked the system to stay awake right now. The
    /// system can still refuse (no logind on Linux), which is only logged.
    pub holding: bool,
}

/// `SetKeepAwake` params.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetKeepAwakeParams {
    pub mode: KeepAwakeMode,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Stored {
    mode: KeepAwakeMode,
}

pub(crate) fn handles(method: &str) -> bool {
    method == GET_METHOD || method == SET_METHOD
}

/// Whether a session on `device_id` has a turn running. A native run or an
/// agent in one of its terminals both count; one blocked on the person
/// (`AwaitingInput`) doesn't.
fn working(sessions: &[Session], device_id: &str) -> bool {
    sessions.iter().any(|session| {
        session.device_id == device_id && session.activity_status() == SessionStatus::Working
    })
}

/// The hold decision, without clocks or the OS: what [`KeepAwake`] asks the
/// system for after each change.
#[derive(Debug, Default)]
struct Hold {
    /// A turn was running at the last update.
    working: bool,
    /// While agents work: held until then after the last turn settled.
    linger_until: Option<Instant>,
}

impl Hold {
    /// Whether to hold the system awake at `now`.
    fn update(
        &mut self,
        mode: KeepAwakeMode,
        working: bool,
        now: Instant,
        delay: Duration,
    ) -> bool {
        let was_working = std::mem::replace(&mut self.working, working);
        match mode {
            KeepAwakeMode::Off => {
                self.linger_until = None;
                false
            }
            KeepAwakeMode::Always => {
                self.linger_until = None;
                true
            }
            KeepAwakeMode::WhileWorking if working => {
                self.linger_until = None;
                true
            }
            KeepAwakeMode::WhileWorking => {
                if was_working {
                    self.linger_until = Some(now + delay);
                }
                match self.linger_until {
                    Some(until) if now < until => true,
                    _ => {
                        self.linger_until = None;
                        false
                    }
                }
            }
        }
    }

    /// When the hold should be looked at again with nothing else changing.
    fn deadline(&self) -> Option<Instant> {
        self.linger_until
    }
}

/// Where the hold goes: the OS ([`SystemHold`]) or a test's recorder.
trait Assertion: Send + 'static {
    fn set(&mut self, hold: bool);
}

/// The OS hold, taken and released on a thread that stays alive while the
/// engine runs. Started on the first hold.
#[derive(Default)]
struct SystemHold {
    tx: Option<std::sync::mpsc::Sender<bool>>,
    /// The thread couldn't start; don't try on every turn.
    failed: bool,
}

impl Assertion for SystemHold {
    fn set(&mut self, hold: bool) {
        if self.tx.is_none() {
            if !hold || self.failed {
                return;
            }
            let (tx, rx) = std::sync::mpsc::channel::<bool>();
            let spawned = std::thread::Builder::new()
                .name("keep-awake".into())
                .spawn(move || run_system_hold(rx));
            match spawned {
                Ok(_) => self.tx = Some(tx),
                Err(error) => {
                    tracing::warn!(%error, "couldn't start the keep-awake thread");
                    self.failed = true;
                    return;
                }
            }
        }
        if let Some(tx) = &self.tx {
            let _ = tx.send(hold);
        }
    }
}

/// The keep-awake thread: holds while told to, releases when told or when
/// the engine drops its end.
fn run_system_hold(rx: std::sync::mpsc::Receiver<bool>) {
    let mut held: Option<sys::Held> = None;
    let mut warned = false;
    for hold in rx {
        if hold && held.is_none() {
            match sys::Held::acquire() {
                Ok(h) => {
                    tracing::info!("keeping this computer awake");
                    held = Some(h);
                }
                Err(error) if !warned => {
                    warned = true;
                    tracing::warn!(%error, "can't keep this computer awake");
                }
                Err(_) => {}
            }
        } else if !hold && held.take().is_some() {
            tracing::info!("letting this computer sleep again");
        }
    }
    if held.take().is_some() {
        tracing::info!("letting this computer sleep again");
    }
}

/// The setting and the task that follows it. Cheap to clone.
#[derive(Clone)]
pub struct KeepAwake {
    inner: Arc<Inner>,
}

struct Inner {
    path: PathBuf,
    supported: bool,
    mode: watch::Sender<KeepAwakeMode>,
    holding: Arc<AtomicBool>,
    /// Serializes saves.
    save: Mutex<()>,
    shutdown: CancellationToken,
}

impl KeepAwake {
    /// Read the saved mode and follow `sessions` (this engine's live status
    /// rows). Unsupported (`supported` false: a Cloud machine) reads as Off,
    /// refuses changes and starts nothing.
    pub fn start(
        data_dir: &Path,
        sessions: watch::Receiver<Vec<Session>>,
        device_id: &str,
        supported: bool,
    ) -> Self {
        Self::start_with(
            data_dir,
            sessions,
            device_id,
            supported && sys::SUPPORTED,
            SystemHold::default(),
            RELEASE_DELAY,
        )
    }

    fn start_with(
        data_dir: &Path,
        sessions: watch::Receiver<Vec<Session>>,
        device_id: &str,
        supported: bool,
        assertion: impl Assertion,
        delay: Duration,
    ) -> Self {
        let path = data_dir.join("keep-awake.json");
        // A missing, corrupt or newer file reads as Off.
        let saved = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Stored>(&bytes).ok())
            .unwrap_or_default()
            .mode;
        let mode = if supported { saved } else { KeepAwakeMode::Off };
        let (mode_tx, mode_rx) = watch::channel(mode);
        let service = Self {
            inner: Arc::new(Inner {
                path,
                supported,
                mode: mode_tx,
                holding: Arc::new(AtomicBool::new(false)),
                save: Mutex::new(()),
                shutdown: CancellationToken::new(),
            }),
        };
        if supported && tokio::runtime::Handle::try_current().is_ok() {
            tokio::spawn(follow(
                mode_rx,
                sessions,
                device_id.to_owned(),
                assertion,
                delay,
                service.inner.holding.clone(),
                service.inner.shutdown.clone(),
            ));
        }
        service
    }

    /// Release the hold and stop following sessions.
    pub fn shutdown(&self) {
        self.inner.shutdown.cancel();
    }

    pub fn status(&self) -> KeepAwakeStatus {
        KeepAwakeStatus {
            mode: *self.inner.mode.borrow(),
            supported: self.inner.supported,
            holding: self.inner.holding.load(Ordering::Relaxed),
        }
    }

    pub fn set(&self, mode: KeepAwakeMode) -> Result<KeepAwakeStatus, EngineError> {
        if !self.inner.supported {
            return Err(EngineError::Other(
                "This computer can’t be kept awake by Halterio.".into(),
            ));
        }
        {
            let _save = self
                .inner
                .save
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let bytes = serde_json::to_vec_pretty(&Stored { mode })
                .map_err(|e| EngineError::Other(e.to_string()))?;
            let tmp = self.inner.path.with_extension("json.tmp");
            std::fs::write(&tmp, bytes)
                .and_then(|()| std::fs::rename(&tmp, &self.inner.path))
                .map_err(|e| EngineError::Other(format!("saving keep-awake.json: {e}")))?;
            self.inner.mode.send_replace(mode);
        }
        tracing::info!(mode = mode.label(), "keep-awake setting changed");
        Ok(self.status())
    }

    pub(crate) async fn dispatch(&self, method: &str, params: Json) -> Result<RpcReply, RpcError> {
        let status = if method == SET_METHOD {
            let params: SetKeepAwakeParams =
                serde_json::from_value(params).map_err(|e| RpcError::BadParams(e.to_string()))?;
            self.set(params.mode)
                .map_err(|e| RpcError::Failed(e.to_string()))?
        } else {
            self.status()
        };
        RpcReply::value(&status)
    }
}

/// Follow the mode and the sessions, and hold or release on each change and
/// when the release delay runs out.
async fn follow(
    mut mode: watch::Receiver<KeepAwakeMode>,
    mut sessions: watch::Receiver<Vec<Session>>,
    device_id: String,
    mut assertion: impl Assertion,
    delay: Duration,
    holding: Arc<AtomicBool>,
    shutdown: CancellationToken,
) {
    let mut hold = Hold::default();
    let mut held = false;
    loop {
        let current = *mode.borrow_and_update();
        let busy = working(&sessions.borrow_and_update(), &device_id);
        let want = hold.update(current, busy, Instant::now(), delay);
        if want != held {
            assertion.set(want);
            held = want;
            holding.store(want, Ordering::Relaxed);
        }
        let deadline = hold.deadline();
        tokio::select! {
            () = shutdown.cancelled() => break,
            changed = mode.changed() => if changed.is_err() { break },
            changed = sessions.changed() => if changed.is_err() { break },
            () = async {
                match deadline {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            } => {}
        }
    }
    if held {
        assertion.set(false);
        holding.store(false, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    const DEVICE: &str = "this";
    const DELAY: Duration = Duration::from_secs(45);

    fn session(id: &str, device: &str, status: SessionStatus) -> Session {
        Session {
            chat_id: id.into(),
            device_id: device.into(),
            status,
            started_at: None,
            updated_at: Utc::now(),
            running_subagents: 0,
            open_dialogs: Vec::new(),
            last_completed_turn: None,
            last_turn_outcome: None,
            terminal_activity: None,
        }
    }

    #[test]
    fn off_never_holds_and_always_always_does() {
        let now = Instant::now();
        let mut hold = Hold::default();
        assert!(!hold.update(KeepAwakeMode::Off, true, now, DELAY));
        assert!(!hold.update(KeepAwakeMode::Off, false, now, DELAY));
        assert_eq!(hold.deadline(), None);
        assert!(hold.update(KeepAwakeMode::Always, false, now, DELAY));
        assert!(hold.update(KeepAwakeMode::Always, true, now, DELAY));
        assert!(hold.update(KeepAwakeMode::Always, false, now + DELAY * 10, DELAY));
        assert_eq!(hold.deadline(), None);
    }

    #[test]
    fn while_working_holds_for_the_delay_after_the_last_turn() {
        let start = Instant::now();
        let mut hold = Hold::default();
        let mode = KeepAwakeMode::WhileWorking;
        assert!(!hold.update(mode, false, start, DELAY), "nothing ran yet");
        assert!(hold.update(mode, true, start, DELAY), "a turn started");
        let settled = start + Duration::from_secs(300);
        assert!(hold.update(mode, false, settled, DELAY), "lingers");
        assert_eq!(hold.deadline(), Some(settled + DELAY));
        // Unrelated changes inside the delay don't restart it.
        assert!(hold.update(mode, false, settled + Duration::from_secs(30), DELAY));
        assert_eq!(hold.deadline(), Some(settled + DELAY));
        assert!(
            !hold.update(mode, false, settled + DELAY, DELAY),
            "released"
        );
        assert_eq!(hold.deadline(), None);
    }

    #[test]
    fn a_turn_inside_the_delay_keeps_holding() {
        let start = Instant::now();
        let mut hold = Hold::default();
        let mode = KeepAwakeMode::WhileWorking;
        hold.update(mode, true, start, DELAY);
        hold.update(mode, false, start + Duration::from_secs(10), DELAY);
        assert!(hold.update(mode, true, start + Duration::from_secs(20), DELAY));
        assert_eq!(hold.deadline(), None, "working again: no release pending");
        let settled = start + Duration::from_secs(90);
        assert!(hold.update(mode, false, settled, DELAY));
        assert_eq!(hold.deadline(), Some(settled + DELAY), "the delay restarts");
    }

    #[test]
    fn leaving_always_or_off_follows_the_turns_at_once() {
        let now = Instant::now();
        let mut hold = Hold::default();
        hold.update(KeepAwakeMode::Always, false, now, DELAY);
        assert!(
            !hold.update(KeepAwakeMode::WhileWorking, false, now, DELAY),
            "nothing is running, so nothing lingers"
        );
        hold.update(KeepAwakeMode::Off, true, now, DELAY);
        assert!(hold.update(KeepAwakeMode::WhileWorking, true, now, DELAY));
        assert!(
            !hold.update(KeepAwakeMode::Off, true, now, DELAY),
            "off wins"
        );
    }

    #[test]
    fn only_running_turns_on_this_device_count() {
        let mut rows = vec![
            session("a", DEVICE, SessionStatus::Idle),
            session("b", DEVICE, SessionStatus::AwaitingInput),
            session("c", DEVICE, SessionStatus::Errored),
            session("d", "other", SessionStatus::Working),
        ];
        assert!(!working(&rows, DEVICE));
        rows.push(session("e", DEVICE, SessionStatus::Working));
        assert!(working(&rows, DEVICE));

        // An agent in a terminal blocked on a permission is waiting, not working.
        let mut blocked = session("f", DEVICE, SessionStatus::Working);
        blocked.terminal_activity = Some(halterio_proto::TerminalActivity {
            terminal_id: "pty".into(),
            updated_at: Utc::now(),
            report: halterio_proto::ProgramStatus {
                id: "worker".into(),
                state: halterio_proto::ProgramState::Blocked,
                kind: Some(halterio_proto::ProgramInputKind::Permission),
                app: None,
                progress: None,
                title: None,
                message: None,
            },
        });
        assert!(!working(std::slice::from_ref(&blocked), DEVICE));
        let mut terminal = blocked.clone();
        terminal.status = SessionStatus::Idle;
        if let Some(activity) = &mut terminal.terminal_activity {
            activity.report.state = halterio_proto::ProgramState::Working;
        }
        assert!(
            working(&[terminal], DEVICE),
            "an agent working in a terminal"
        );
    }

    #[derive(Clone, Default)]
    struct Recorder(Arc<Mutex<Vec<bool>>>);

    impl Assertion for Recorder {
        fn set(&mut self, hold: bool) {
            self.0.lock().unwrap().push(hold);
        }
    }

    impl Recorder {
        fn calls(&self) -> Vec<bool> {
            self.0.lock().unwrap().clone()
        }
    }

    async fn settle() {
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn several_sessions_hold_until_the_last_settles_plus_the_delay() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = watch::channel(Vec::new());
        let recorder = Recorder::default();
        let service = KeepAwake::start_with(dir.path(), rx, DEVICE, true, recorder.clone(), DELAY);
        settle().await;
        assert_eq!(service.status().mode, KeepAwakeMode::Off);
        service.set(KeepAwakeMode::WhileWorking).unwrap();
        settle().await;
        assert!(recorder.calls().is_empty(), "nothing runs yet");

        tx.send_replace(vec![
            session("a", DEVICE, SessionStatus::Working),
            session("b", DEVICE, SessionStatus::Working),
        ]);
        settle().await;
        assert_eq!(recorder.calls(), [true]);
        assert!(service.status().holding);

        // One finishes, the other keeps going well past the delay.
        tx.send_replace(vec![
            session("a", DEVICE, SessionStatus::Idle),
            session("b", DEVICE, SessionStatus::Working),
        ]);
        tokio::time::sleep(DELAY * 3).await;
        settle().await;
        assert_eq!(recorder.calls(), [true]);

        // The approval wait doesn't count; the delay starts here.
        tx.send_replace(vec![
            session("a", DEVICE, SessionStatus::Idle),
            session("b", DEVICE, SessionStatus::AwaitingInput),
        ]);
        tokio::time::sleep(DELAY - Duration::from_secs(1)).await;
        settle().await;
        assert_eq!(recorder.calls(), [true], "still inside the delay");
        tokio::time::sleep(Duration::from_secs(2)).await;
        settle().await;
        assert_eq!(recorder.calls(), [true, false]);
        assert!(!service.status().holding);

        // Always holds with nothing running; Off lets go; shutdown is quiet.
        service.set(KeepAwakeMode::Always).unwrap();
        settle().await;
        assert_eq!(recorder.calls(), [true, false, true]);
        service.set(KeepAwakeMode::Off).unwrap();
        settle().await;
        assert_eq!(recorder.calls(), [true, false, true, false]);
        service.shutdown();
        settle().await;
        assert_eq!(recorder.calls(), [true, false, true, false]);
    }

    #[tokio::test(start_paused = true)]
    async fn the_mode_is_saved_and_shutdown_releases() {
        let dir = tempfile::tempdir().unwrap();
        let (_tx, rx) = watch::channel(Vec::new());
        let first = KeepAwake::start_with(
            dir.path(),
            rx.clone(),
            DEVICE,
            true,
            Recorder::default(),
            DELAY,
        );
        first.set(KeepAwakeMode::Always).unwrap();
        first.shutdown();

        let recorder = Recorder::default();
        let second = KeepAwake::start_with(dir.path(), rx, DEVICE, true, recorder.clone(), DELAY);
        settle().await;
        assert_eq!(second.status().mode, KeepAwakeMode::Always);
        assert_eq!(recorder.calls(), [true], "Always holds from the start");
        second.shutdown();
        settle().await;
        assert_eq!(recorder.calls(), [true, false]);
        assert!(!second.status().holding);
    }

    #[tokio::test(start_paused = true)]
    async fn unsupported_reads_as_off_and_refuses_changes() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("keep-awake.json"), r#"{"mode":"always"}"#).unwrap();
        let (_tx, rx) = watch::channel(vec![session("a", DEVICE, SessionStatus::Working)]);
        let recorder = Recorder::default();
        let service = KeepAwake::start_with(dir.path(), rx, DEVICE, false, recorder.clone(), DELAY);
        settle().await;
        let status = service.status();
        assert_eq!(status.mode, KeepAwakeMode::Off);
        assert!(!status.supported);
        assert!(service.set(KeepAwakeMode::Always).is_err());
        settle().await;
        assert!(recorder.calls().is_empty());
    }

    #[test]
    fn a_corrupt_file_reads_as_off_and_the_wire_names_are_stable() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("keep-awake.json"), b"{not json").unwrap();
        let (_tx, rx) = watch::channel(Vec::new());
        let service =
            KeepAwake::start_with(dir.path(), rx, DEVICE, true, Recorder::default(), DELAY);
        assert_eq!(service.status().mode, KeepAwakeMode::Off);
        assert_eq!(
            serde_json::to_value(KeepAwakeMode::WhileWorking).unwrap(),
            serde_json::json!("whileWorking")
        );
    }
}
