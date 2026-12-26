//! IM23: restart into a downloaded update once Halterio has been idle for
//! [`IDLE_FOR`] (docs/design/update-when-idle.md).
//!
//! Settings → About → "Restart to update when idle", off by default and kept
//! on this computer (`update-when-idle.json` in the app's data folder). With
//! it on and an update staged (`Flow::Ready`), one app-wide check
//! (`crate::shell::idle_update`) looks once a minute ([`TICK`]) at whether
//! each window is busy ([`Busy`]) and reports to the one [`IdleClock`] on
//! [`super::AppUpdate`]; when no window has been busy for [`IDLE_FOR`], it
//! restarts the app the way "Restart to update" does (`install_for_restart`,
//! then the normal relaunch). Nothing runs while the switch is off or no
//! update is staged.
//!
//! Only the app restarts: the background engine keeps running its sessions,
//! and the relaunched app reports an engine older than itself as it already
//! does (DAN-107). The engine's own `HALTERIO_AUTO_UPDATE` is unchanged.

use std::path::Path;
use std::time::{Duration, Instant};

use super::Flow;

/// How long every window must have been idle.
pub const IDLE_FOR: Duration = Duration::from_secs(15 * 60);
/// How often an armed window looks.
pub const TICK: Duration = Duration::from_secs(60);
/// The switch's file in the app's data folder.
pub const FILE: &str = "update-when-idle.json";
/// A shorter wait than [`IDLE_FOR`], in seconds, for trying it out.
pub const IDLE_FOR_ENV: &str = "HALTERIO_IDLE_RESTART_AFTER_SECS";

/// [`IDLE_FOR`], or what [`IDLE_FOR_ENV`] says.
pub fn idle_for() -> Duration {
    std::env::var(IDLE_FOR_ENV)
        .ok()
        .and_then(|secs| secs.trim().parse::<u64>().ok())
        .filter(|secs| *secs > 0)
        .map_or(IDLE_FOR, Duration::from_secs)
}

/// How often to look: [`TICK`], or more often for a shorter wait.
pub fn tick() -> Duration {
    TICK.min(idle_for() / 4).max(Duration::from_secs(1))
}

/// What keeps one window from restarting now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Busy {
    /// A session on this computer has a turn running or waits on the person.
    pub session_running: bool,
    /// A terminal tab is open.
    pub terminal_open: bool,
    /// A composer holds unsent text or files, or a send (and its upload) is
    /// still going.
    pub unsent_work: bool,
    /// A file has unsaved edits.
    pub unsaved_file: bool,
    /// A dialog is open.
    pub dialog_open: bool,
    /// A voice session is live.
    pub voice_live: bool,
}

impl Busy {
    pub fn any(&self) -> bool {
        let Self {
            session_running,
            terminal_open,
            unsent_work,
            unsaved_file,
            dialog_open,
            voice_live,
        } = *self;
        session_running || terminal_open || unsent_work || unsaved_file || dialog_open || voice_live
    }

    /// For the log: what held it.
    pub fn reasons(&self) -> Vec<&'static str> {
        [
            (self.session_running, "a session is running"),
            (self.terminal_open, "a terminal is open"),
            (self.unsent_work, "unsent composer text or a send in progress"),
            (self.unsaved_file, "a file has unsaved edits"),
            (self.dialog_open, "a dialog is open"),
            (self.voice_live, "a voice session is live"),
        ]
        .into_iter()
        .filter_map(|(on, why)| on.then_some(why))
        .collect()
    }
}

/// Since when nothing has been busy, across every window.
#[derive(Debug, Default)]
pub struct IdleClock {
    /// `None` while disarmed (switch off, or nothing staged).
    quiet_since: Option<Instant>,
}

impl IdleClock {
    /// Start counting at `now` (the update was staged, or the switch turned
    /// on). Already armed: unchanged.
    pub fn arm(&mut self, now: Instant) {
        self.quiet_since.get_or_insert(now);
    }

    pub fn disarm(&mut self) {
        self.quiet_since = None;
    }

    pub fn armed(&self) -> bool {
        self.quiet_since.is_some()
    }

    /// A window's report at `now`: busy now, and the last input it had while
    /// it was in front. Either moves the quiet start forward, never back.
    pub fn observe(&mut self, busy: bool, last_input: Option<Instant>, now: Instant) {
        let Some(quiet) = &mut self.quiet_since else {
            return;
        };
        if busy {
            *quiet = (*quiet).max(now);
        }
        if let Some(input) = last_input {
            *quiet = (*quiet).max(input.min(now));
        }
    }

    pub fn quiet_since(&self) -> Option<Instant> {
        self.quiet_since
    }
}

/// Move `flow` to `next`. A change disarms `clock`: the wait for a staged
/// update starts when it is staged (the first check after), so time spent
/// downloading, or before a failed install, never counts as quiet.
pub fn set_flow(flow: &mut Flow, clock: &mut IdleClock, next: Flow) {
    if *flow != next {
        clock.disarm();
    }
    *flow = next;
}

/// Whether to restart now: the switch is on, this install updates itself, an
/// update is staged, and nothing has been busy for [`IDLE_FOR`].
pub fn should_restart(
    enabled: bool,
    self_updating: bool,
    flow: &Flow,
    quiet_since: Option<Instant>,
    now: Instant,
) -> bool {
    should_restart_after(IDLE_FOR, enabled, self_updating, flow, quiet_since, now)
}

/// [`should_restart`] with another wait than [`IDLE_FOR`] ([`idle_for`]).
pub fn should_restart_after(
    idle_for: Duration,
    enabled: bool,
    self_updating: bool,
    flow: &Flow,
    quiet_since: Option<Instant>,
    now: Instant,
) -> bool {
    armed(enabled, self_updating, flow)
        && quiet_since.is_some_and(|since| now.saturating_duration_since(since) >= idle_for)
}

/// Whether windows should be checking: [`should_restart`] without the clock.
pub fn armed(enabled: bool, self_updating: bool, flow: &Flow) -> bool {
    enabled && self_updating && matches!(flow, Flow::Ready { .. })
}

#[derive(serde::Serialize, serde::Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Stored {
    enabled: bool,
}

/// The saved switch. Missing or unreadable: off.
pub fn load_enabled(data_dir: &Path) -> bool {
    std::fs::read(data_dir.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Stored>(&bytes).ok())
        .unwrap_or_default()
        .enabled
}

pub fn save_enabled(data_dir: &Path, enabled: bool) -> std::io::Result<()> {
    std::fs::create_dir_all(data_dir)?;
    let path = data_dir.join(FILE);
    let tmp = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(&Stored { enabled }).map_err(std::io::Error::other)?;
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, &path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const MIN: Duration = Duration::from_secs(60);

    fn ready() -> Flow {
        Flow::Ready {
            version: "0.8.0".into(),
            staged: PathBuf::from("/tmp/staged"),
        }
    }

    #[test]
    fn restarts_only_after_fifteen_quiet_minutes_with_an_update_staged() {
        let t0 = Instant::now();
        let mut clock = IdleClock::default();
        // Nothing staged yet: not armed, reports change nothing.
        clock.observe(true, None, t0);
        assert!(!clock.armed());
        assert!(!should_restart(true, true, &ready(), clock.quiet_since(), t0 + IDLE_FOR));

        clock.arm(t0);
        let due = |clock: &IdleClock, at| should_restart(true, true, &ready(), clock.quiet_since(), at);
        assert!(!due(&clock, t0 + 14 * MIN));
        assert!(due(&clock, t0 + 15 * MIN));
        // Arming again (another window, a second status) doesn't restart the count.
        clock.arm(t0 + 10 * MIN);
        assert!(due(&clock, t0 + 15 * MIN));
    }

    #[test]
    fn anything_busy_starts_the_fifteen_minutes_again() {
        let t0 = Instant::now();
        let mut clock = IdleClock::default();
        clock.arm(t0);
        let due = |clock: &IdleClock, at| should_restart(true, true, &ready(), clock.quiet_since(), at);
        // A session runs at minute 10.
        clock.observe(true, None, t0 + 10 * MIN);
        assert!(!due(&clock, t0 + 15 * MIN));
        assert!(!due(&clock, t0 + 24 * MIN));
        assert!(due(&clock, t0 + 25 * MIN));
        // Input at minute 30, reported a minute later: counts from the input.
        clock.observe(false, Some(t0 + 30 * MIN), t0 + 31 * MIN);
        assert!(!due(&clock, t0 + 44 * MIN));
        assert!(due(&clock, t0 + 45 * MIN));
        // An older input or an idle report never moves it back.
        clock.observe(false, Some(t0), t0 + 46 * MIN);
        assert_eq!(clock.quiet_since(), Some(t0 + 30 * MIN));
        // Disarmed: never.
        clock.disarm();
        assert!(!due(&clock, t0 + 120 * MIN));
    }

    #[test]
    fn a_new_staging_waits_the_whole_time_again() {
        let t0 = Instant::now();
        let mut flow = ready();
        let mut clock = IdleClock::default();
        clock.arm(t0);
        // The idle restart's install fails at minute 15, and the hourly check
        // stages the update again at minute 75, half a minute after a session
        // nobody watched finished.
        set_flow(&mut flow, &mut clock, Flow::Failed { version: "0.8.0".into(), message: "x".into() });
        assert!(!clock.armed());
        set_flow(&mut flow, &mut clock, Flow::Downloading { version: "0.8.0".into() });
        set_flow(&mut flow, &mut clock, ready());
        clock.arm(t0 + 75 * MIN);
        let due = |clock: &IdleClock, at| should_restart(true, true, &flow, clock.quiet_since(), at);
        assert!(!due(&clock, t0 + 76 * MIN));
        assert!(!due(&clock, t0 + 89 * MIN));
        assert!(due(&clock, t0 + 90 * MIN));
        // Setting the same flow again (a repeated status) keeps the count.
        let mut same = ready();
        set_flow(&mut same, &mut clock, ready());
        assert_eq!(clock.quiet_since(), Some(t0 + 75 * MIN));
    }

    #[test]
    fn off_unstaged_or_not_self_updating_never_restarts() {
        let t0 = Instant::now();
        let later = t0 + 10 * IDLE_FOR;
        assert!(!should_restart(false, true, &ready(), Some(t0), later));
        assert!(!should_restart(true, false, &ready(), Some(t0), later));
        for flow in [
            Flow::Idle,
            Flow::Downloading { version: "0.8.0".into() },
            Flow::Failed { version: "0.8.0".into(), message: "x".into() },
            Flow::Installed,
        ] {
            assert!(!should_restart(true, true, &flow, Some(t0), later), "{flow:?}");
            assert!(!armed(true, true, &flow));
        }
        assert!(armed(true, true, &ready()));
        assert!(!armed(false, true, &ready()));
    }

    #[test]
    fn a_shorter_wait_can_be_asked_for_to_try_it_out() {
        let t0 = Instant::now();
        let wait = Duration::from_secs(20);
        let after = |at| should_restart_after(wait, true, true, &ready(), Some(t0), at);
        assert!(!after(t0 + Duration::from_secs(19)));
        assert!(after(t0 + wait));
        assert!(!should_restart_after(wait, false, true, &ready(), Some(t0), t0 + wait));
        // Unset: fifteen minutes, looked at once a minute.
        if std::env::var_os(IDLE_FOR_ENV).is_none() {
            assert_eq!(idle_for(), IDLE_FOR);
            assert_eq!(tick(), TICK);
        }
    }

    #[test]
    fn every_kind_of_work_counts_as_busy() {
        assert!(!Busy::default().any());
        let each = [
            Busy { session_running: true, ..Default::default() },
            Busy { terminal_open: true, ..Default::default() },
            Busy { unsent_work: true, ..Default::default() },
            Busy { unsaved_file: true, ..Default::default() },
            Busy { dialog_open: true, ..Default::default() },
            Busy { voice_live: true, ..Default::default() },
        ];
        for busy in each {
            assert!(busy.any(), "{busy:?}");
            assert_eq!(busy.reasons().len(), 1);
        }
    }

    #[test]
    fn the_switch_is_off_until_saved() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!load_enabled(dir.path()));
        save_enabled(dir.path(), true).unwrap();
        assert!(load_enabled(dir.path()));
        save_enabled(dir.path(), false).unwrap();
        assert!(!load_enabled(dir.path()));
        std::fs::write(dir.path().join(FILE), b"{oops").unwrap();
        assert!(!load_enabled(dir.path()));
    }
}
