//! Desktop banners, posted by the engine so they keep coming with the app's
//! window closed: a run finished, an agent is waiting on you, a run failed,
//! the connection went away, agent updates are ready.
//!
//! Only desktop engines post (the app's background engine and its
//! in-process fallback call [`enable`]); a server or Cloud machine never
//! does. The decision is the one the app used to make itself:
//!
//! - one baseline per session; a row's first appearance seeds it silently,
//!   so a boot or replay never rings;
//! - a side chat rings only when it needs the person: a question or a
//!   failure, titled "<parent> › <child>" (Phase 7 O4). Its finished turns
//!   go to the parent agent instead (`parent_wake.rs`), so they never ring;
//! - preferences come from the app's `ui-settings.json` (read when a banner
//!   is due, so changes apply at once): `notificationsEnabled`,
//!   `notificationsBackgroundOnly`, `agentUpdateNotifications`;
//! - a session's notification level (`crate::notify_level`, IM15) can keep
//!   its finished runs, or everything, from ringing;
//! - a bug's digest rings when it lists something new that needs the person
//!   (`crate::hive_notify`), and then its run doesn't also ring "Run
//!   finished";
//! - "background only" holds a session's banner while an app window is
//!   focused with that session open in it, as viewports report through
//!   `SetViewportFocus` (`crate::notify_hold`; the app's chime covers that
//!   case). Connection and agent-update banners wait while any window is
//!   focused.
//!
//! The app keeps the chimes; it uses [`SessionNotificationState`] and
//! [`ConnectivityNotificationState`] for them, so sound and banner always
//! agree on what happened.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::notify_hold::{OpenSession, holds_session_banner};
use halterio_proto::view::{Indicator, effective_indicator};
use halterio_proto::{Chat, ConnectivityState, HarnessUpdatePhase, HarnessUpdateStatus, Session};

static ENABLED: AtomicBool = AtomicBool::new(false);

/// This process shows desktop banners: engines assembled from now on post
/// them (and advertise [`halterio_proto::capabilities::DESKTOP_NOTIFICATIONS_V1`]).
pub fn enable() {
    ENABLED.store(true, Ordering::SeqCst);
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::SeqCst)
}

/// What a transition calls for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ping {
    /// A run finished.
    Done,
    /// An agent is waiting on an answer.
    Request,
    /// A run failed, or the connection went away.
    Attention,
}

/// Notification baseline is separate from the visual activity indicator:
/// going idle can mean cancellation, expiry, or an internal handoff.
#[derive(Debug, Clone)]
pub struct SessionNotificationState {
    indicator: Indicator,
    last_completed_turn: Option<String>,
    fresh: bool,
    /// The dialogs its agent waits on (`crate::agent_dialogs`), by id.
    dialogs: Vec<String>,
}

impl SessionNotificationState {
    pub fn new(session: &Session, now: chrono::DateTime<chrono::Utc>) -> Self {
        Self {
            indicator: effective_indicator(Some(session), now),
            last_completed_turn: session.last_completed_turn.clone(),
            fresh: now
                .signed_duration_since(session.updated_at)
                .num_milliseconds()
                <= halterio_proto::view::SESSION_STALE_MS,
            dialogs: session.open_dialogs.iter().map(|open| open.id.clone()).collect(),
        }
    }

    /// Call after saving the new baseline, including when delivery is pending
    /// or outputs are disabled. Suppressed pings must never be replayed later.
    pub fn ping_since(&self, prev: &Self, send_pending: bool) -> Option<Ping> {
        if self.indicator == Indicator::Errored && prev.indicator != Indicator::Errored {
            return Some(Ping::Attention);
        }
        if self.indicator == Indicator::AwaitingInput && prev.indicator != Indicator::AwaitingInput
        {
            return Some(Ping::Request);
        }
        // A new dialog asks for the person when it opens; the turn that asked
        // ending right after isn't more news.
        if self.dialogs.iter().any(|id| !prev.dialogs.contains(id)) {
            return Some(Ping::Request);
        }
        if !send_pending
            && self.fresh
            && self.dialogs.is_empty()
            && self.last_completed_turn.is_some()
            && self.last_completed_turn != prev.last_completed_turn
        {
            return Some(Ping::Done);
        }
        None
    }
}

/// What `ping` on `chat` comes to: a top-level chat rings for all of them;
/// a side chat only for a question or a failure, because its finished turns
/// report to the parent agent (agent-orchestration §4 O4). The app's chimes
/// use the same rule, so sound and banner agree.
pub fn chat_ping(chat: &Chat, ping: Ping) -> Option<Ping> {
    ping_for(chat.is_top_level(), ping)
}

/// [`chat_ping`] for a chat known only by whether it is top level.
pub fn ping_for(top_level: bool, ping: Ping) -> Option<Ping> {
    (top_level || ping != Ping::Done).then_some(ping)
}

/// A banner's title: the chat's own, or "<parent> › <child>" for a side chat
/// whose parent is listed, so the person can tell which fan-out it is.
pub fn banner_title(chat: &Chat, chats: &[Chat]) -> String {
    let own = |chat: &Chat, fallback: &str| {
        chat.title
            .clone()
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| fallback.into())
    };
    if chat.is_top_level() {
        return own(chat, "New session");
    }
    let child = own(chat, "Side chat");
    match chat
        .parent_chat_id
        .as_deref()
        .and_then(|parent| chats.iter().find(|c| c.id == parent))
    {
        Some(parent) => format!("{} \u{203a} {child}", own(parent, "New session")),
        None => child,
    }
}

/// The engine already holds raw transport degradation for four seconds before
/// exposing `Offline` or `Reconnecting`. Notify once when that durable state is
/// first crossed; booting into an outage is seeded silently.
pub fn connectivity_ping_since(
    current: ConnectivityState,
    previous: ConnectivityState,
) -> Option<Ping> {
    let degraded = matches!(
        current,
        ConnectivityState::Offline | ConnectivityState::Reconnecting
    );
    let was_degraded = matches!(
        previous,
        ConnectivityState::Offline | ConnectivityState::Reconnecting
    );
    (degraded && !was_degraded).then_some(Ping::Attention)
}

/// A fresh observer can see `Connected` while the four-second degradation
/// grace is still measuring an outage that predates it. Arm alerts only
/// after a longer healthy observation, or after recovery from a boot-time
/// outage. Runtime replacement resets the observation flag.
#[derive(Debug, Default)]
pub struct ConnectivityNotificationState {
    previous: Option<ConnectivityState>,
    first_observed_at: Option<Instant>,
    armed: bool,
}

impl ConnectivityNotificationState {
    const STARTUP_QUIET: Duration = Duration::from_secs(5);

    pub fn update(
        &mut self,
        current: ConnectivityState,
        observed: bool,
        now: Instant,
    ) -> Option<Ping> {
        if !observed {
            *self = Self::default();
            return None;
        }
        let first = *self.first_observed_at.get_or_insert(now);
        let previous = self.previous.replace(current);
        if !self.armed {
            if now.duration_since(first) >= Self::STARTUP_QUIET {
                self.armed = true;
                return previous.and_then(|previous| connectivity_ping_since(current, previous));
            }
            return None;
        }
        previous.and_then(|previous| connectivity_ping_since(current, previous))
    }
}

/// Which app windows are focused, and the session open in each, as their
/// viewports report. A report goes stale after [`Self::TTL`] — focused
/// viewports repeat it — so a viewport that died focused never holds banners
/// back for good.
#[derive(Clone, Default)]
pub struct ViewportFocus(Arc<Mutex<HashMap<String, (Instant, OpenSession)>>>);

impl ViewportFocus {
    pub const TTL: Duration = Duration::from_secs(45);

    pub fn set(&self, viewport: &str, focused: bool) {
        self.set_open(viewport, focused, OpenSession::Unknown);
    }

    /// [`Self::set`] with the session open in that viewport.
    pub fn set_open(&self, viewport: &str, focused: bool, open: OpenSession) {
        self.set_open_at(viewport, focused, open, Instant::now());
    }

    #[cfg(test)]
    fn set_at(&self, viewport: &str, focused: bool, now: Instant) {
        self.set_open_at(viewport, focused, OpenSession::Unknown, now);
    }

    fn set_open_at(&self, viewport: &str, focused: bool, open: OpenSession, now: Instant) {
        let mut map = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if focused {
            map.insert(viewport.to_owned(), (now, open));
        } else {
            map.remove(viewport);
        }
    }

    /// What each focused viewport shows.
    pub fn focused(&self) -> Vec<OpenSession> {
        self.focused_at(Instant::now())
    }

    fn focused_at(&self, now: Instant) -> Vec<OpenSession> {
        let mut map = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.retain(|_, (at, _)| now.saturating_duration_since(*at) < Self::TTL);
        map.values().map(|(_, open)| open.clone()).collect()
    }

    /// Some app window is focused.
    pub fn any(&self) -> bool {
        self.any_at(Instant::now())
    }

    fn any_at(&self, now: Instant) -> bool {
        !self.focused_at(now).is_empty()
    }
}

/// Whether the app's settings allow desktop banners at all.
pub(crate) fn banners_enabled(data_dir: &Path) -> bool {
    Prefs::read(data_dir).enabled
}

/// The app's banner preferences, from `{data_dir}/ui-settings.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Prefs {
    enabled: bool,
    background_only: bool,
    agent_updates: bool,
}

impl Prefs {
    fn read(data_dir: &Path) -> Self {
        let value = std::fs::read(data_dir.join("ui-settings.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
        Self::from_value(value.as_ref())
    }

    fn from_value(value: Option<&serde_json::Value>) -> Self {
        let flag = |key: &str| {
            value
                .and_then(|v| v.get(key))
                .and_then(|v| v.as_bool())
                .unwrap_or(true)
        };
        Self {
            enabled: flag("notificationsEnabled"),
            background_only: flag("notificationsBackgroundOnly"),
            agent_updates: flag("agentUpdateNotifications"),
        }
    }
}

const VERSIONLESS: &str = "versionless";

fn versionless_key(device: &str, harness: halterio_proto::HarnessId) -> String {
    format!("{device}:{harness:?}:{VERSIONLESS}")
}

/// One banner per release: versioned releases deduplicate by version,
/// versionless availability until the agent reports current again.
fn update_key(device: &str, status: &HarnessUpdateStatus) -> Option<String> {
    if status.phase != HarnessUpdatePhase::Available {
        return None;
    }
    Some(match status.latest_version.as_deref() {
        Some(version) => format!("{device}:{:?}:{version}", status.harness),
        None => versionless_key(device, status.harness),
    })
}

/// Posts one banner (and fires the notification hook, IM38, for it).
type Post = Box<dyn Fn(crate::notify_hook::Kind, &str, &str, Option<&str>) + Send>;

/// The decision state, separate from the watches so it can be driven by tests.
struct Notifier {
    data_dir: PathBuf,
    device: String,
    focus: ViewportFocus,
    post: Post,
    baselines: HashMap<String, SessionNotificationState>,
    connectivity: ConnectivityNotificationState,
    updates_seen: HashSet<String>,
    levels: crate::notify_level::LevelSource,
    hive: crate::hive_notify::HiveBanners,
}

impl Notifier {
    fn new(data_dir: PathBuf, device: String, focus: ViewportFocus, post: Post) -> Self {
        Self {
            data_dir,
            device,
            focus,
            post,
            baselines: HashMap::new(),
            connectivity: ConnectivityNotificationState::default(),
            updates_seen: HashSet::new(),
            levels: crate::notify_level::none(),
            hive: Default::default(),
        }
    }

    /// Whether a banner may show now (and its preferences, read fresh).
    fn allowed(&self) -> Option<Prefs> {
        let prefs = Prefs::read(&self.data_dir);
        (prefs.enabled && !(prefs.background_only && self.focus.any())).then_some(prefs)
    }

    fn sessions(
        &mut self,
        sessions: &[Session],
        chats: &[Chat],
        now: chrono::DateTime<chrono::Utc>,
    ) {
        let mut due = Vec::new();
        for session in sessions {
            let status = SessionNotificationState::new(session, now);
            // Advance every baseline, even if its chat hasn't arrived yet.
            // Only a new ping needs a lookup in the chat list.
            let Some(prev) = self.baselines.get_mut(&session.chat_id) else {
                self.baselines.insert(session.chat_id.clone(), status);
                continue;
            };
            let ping = status.ping_since(prev, false);
            *prev = status;
            if let Some(ping) = ping
                && let Some(chat) = chats.iter().find(|chat| chat.id == session.chat_id)
                && let Some(ping) = chat_ping(chat, ping)
                && !(ping == Ping::Done && self.hive.covers_done(&session.chat_id, Instant::now()))
            {
                due.push((chat, ping));
            }
        }
        if due.is_empty() {
            return;
        }
        let prefs = Prefs::read(&self.data_dir);
        if !prefs.enabled {
            return;
        }
        let focused = self.focus.focused();
        let levels = (self.levels)();
        for (chat, ping) in due {
            let chat_id = &chat.id;
            if !crate::notify_level::rings(chats, &levels, chat_id, ping) {
                tracing::debug!(chat = %chat_id, "desktop banner held: the session's notification level");
                continue;
            }
            if holds_session_banner(prefs.background_only, focused.iter(), chat_id, Some(chat)) {
                tracing::debug!(chat = %chat_id, "desktop banner held: the session is open");
                continue;
            }
            let body = match ping {
                Ping::Done => "Run finished",
                Ping::Request => "Waiting on your input",
                Ping::Attention => "Run failed",
            };
            tracing::info!(chat = %chat_id, body, "desktop banner");
            let title = banner_title(chat, chats);
            (self.post)(ping.into(), &title, body, Some(chat_id));
        }
    }

    /// What the bugs' digests and outcomes say needs the person now. Returns
    /// when to look again: a digest banner is due, or a line is back.
    fn hive_needs(
        &mut self,
        preferences: &halterio_proto::SidebarPreferencesState,
        now: Instant,
    ) -> Option<Instant> {
        self.hive.observe_all(
            &preferences.hive_needs,
            &preferences.hive_outcomes,
            &preferences.hive,
            now,
            chrono::Utc::now(),
            chrono::Local::now().date_naive(),
        )
    }

    /// Post the digest banners due at `now`. Returns when the next is due.
    fn hive_due(&mut self, sessions: &[Session], chats: &[Chat], now: Instant) -> Option<Instant> {
        let due = self.hive.due(now);
        if due.is_empty() {
            return self.hive.next_due();
        }
        let prefs = Prefs::read(&self.data_dir);
        let focused = self.focus.focused();
        let levels = (self.levels)();
        let wall = chrono::Utc::now();
        for banner in due {
            let Some(chat) = chats.iter().find(|chat| chat.id == banner.chat_id) else {
                continue;
            };
            // The question of the session that wrote it rang already (the
            // bug's own, or one of its conversations).
            let writer = banner.from.first().map_or(chat.id.as_str(), String::as_str);
            let asking = sessions.iter().any(|session| {
                banner.from.iter().any(|by| *by == session.chat_id)
                    && effective_indicator(Some(session), wall) == Indicator::AwaitingInput
            });
            if asking
                || !prefs.enabled
                || !crate::notify_level::rings(chats, &levels, &chat.id, Ping::Request)
                || holds_session_banner(prefs.background_only, focused.iter(), &chat.id, Some(chat))
            {
                tracing::debug!(chat = %chat.id, asking, "digest banner held");
                continue;
            }
            let name = chat
                .title
                .clone()
                .filter(|title| !title.trim().is_empty())
                .unwrap_or_else(|| "A bug".into());
            tracing::info!(chat = %chat.id, count = banner.count, "digest banner");
            (self.post)(
                crate::notify_hook::Kind::Request,
                &banner.title(&name),
                &banner.body(),
                Some(writer),
            );
            self.hive.rang(&banner, now);
        }
        self.hive.next_due()
    }

    fn connectivity(&mut self, state: ConnectivityState, now: Instant) {
        if self.connectivity.update(state, true, now).is_none() || self.allowed().is_none() {
            return;
        }
        let body = match state {
            ConnectivityState::Offline => "Your device is offline",
            _ => "Halterio is trying to reconnect",
        };
        (self.post)(crate::notify_hook::Kind::Attention, "Connection unavailable", body, None);
    }

    /// New releases not bannered yet (a confirmed current/updated status
    /// re-arms versionless availability).
    fn unseen_updates(&mut self, statuses: &[HarnessUpdateStatus]) -> Vec<String> {
        for status in statuses {
            if matches!(
                status.phase,
                HarnessUpdatePhase::Current | HarnessUpdatePhase::Updated
            ) {
                self.updates_seen
                    .remove(&versionless_key(&self.device, status.harness));
            }
        }
        statuses
            .iter()
            .filter_map(|status| update_key(&self.device, status))
            .filter(|key| !self.updates_seen.contains(key))
            .collect()
    }

    /// Release discoveries finish independently, so the caller debounces and
    /// this delivers one aggregate banner for everything new.
    fn updates(&mut self, statuses: &[HarnessUpdateStatus]) {
        let new = self.unseen_updates(statuses);
        if new.is_empty() {
            return;
        }
        let count = new.len();
        self.updates_seen.extend(new);
        if !self.allowed().is_some_and(|prefs| prefs.agent_updates) {
            return;
        }
        let body = if count == 1 {
            "A coding agent update is ready"
        } else {
            "Coding agent updates are ready"
        };
        (self.post)(
            crate::notify_hook::Kind::Notice,
            &format!(
                "{count} agent update{} available",
                if count == 1 { "" } else { "s" }
            ),
            body,
            Some(halterio_notify::AGENT_UPDATES_TARGET),
        );
    }
}

/// Watch this engine's sessions, connectivity and agent updates and post
/// banners for them until the runtime shuts down.
pub(crate) fn spawn(core: &crate::EngineCore, data_dir: PathBuf) -> tokio::task::JoinHandle<()> {
    let mut sessions = core
        .workspace
        .merged_sessions_watch(core.sessions.watch_sessions());
    let mut chats = core.workspace.watch_chats();
    let mut connectivity = core.doc_host.watch_connectivity();
    let mut updates = core.harness_updates.watch();
    let mut preferences = core.workspace.watch_sidebar_preferences();
    let hook_dir = data_dir.clone();
    let mut notifier = Notifier::new(
        data_dir,
        core.device_id.clone(),
        core.viewport_focus.clone(),
        Box::new(move |kind, title, body, target| {
            crate::notify_hook::post(&hook_dir, kind, title, body, target)
        }),
    );
    notifier.levels = crate::notify_level::from_workspace(&core.workspace);
    tokio::spawn(async move {
        const UPDATE_DEBOUNCE: Duration = Duration::from_secs(1);
        // Seed every baseline silently.
        notifier.sessions(
            &sessions.borrow_and_update(),
            &chats.borrow_and_update(),
            chrono::Utc::now(),
        );
        notifier.connectivity(connectivity.borrow_and_update().state, Instant::now());
        let mut hive_due = notifier
            .hive_needs(&preferences.borrow_and_update(), Instant::now())
            .map(tokio::time::Instant::from_std);
        let mut updates_due: Option<tokio::time::Instant> =
            Some(tokio::time::Instant::now() + UPDATE_DEBOUNCE);
        loop {
            tokio::select! {
                changed = sessions.changed() => {
                    if changed.is_err() { break; }
                    let sessions = sessions.borrow_and_update().clone();
                    notifier.sessions(&sessions, &chats.borrow(), chrono::Utc::now());
                }
                changed = chats.changed() => {
                    if changed.is_err() { break; }
                    let chats = chats.borrow_and_update().clone();
                    notifier.sessions(&sessions.borrow(), &chats, chrono::Utc::now());
                }
                changed = connectivity.changed() => {
                    if changed.is_err() { break; }
                    let state = connectivity.borrow_and_update().state;
                    notifier.connectivity(state, Instant::now());
                }
                changed = preferences.changed() => {
                    if changed.is_err() { break; }
                    let preferences = preferences.borrow_and_update().clone();
                    hive_due = notifier
                        .hive_needs(&preferences, Instant::now())
                        .map(tokio::time::Instant::from_std);
                }
                _ = async {
                    match hive_due {
                        Some(at) => tokio::time::sleep_until(at).await,
                        None => std::future::pending().await,
                    }
                } => {
                    let (sessions, chats) = (sessions.borrow().clone(), chats.borrow().clone());
                    // A line that was put off may be back.
                    let listed = preferences.borrow().clone();
                    notifier.hive_needs(&listed, Instant::now());
                    hive_due = notifier
                        .hive_due(&sessions, &chats, Instant::now())
                        .map(tokio::time::Instant::from_std);
                }
                changed = updates.changed() => {
                    if changed.is_err() { break; }
                    updates.borrow_and_update();
                    updates_due.get_or_insert(tokio::time::Instant::now() + UPDATE_DEBOUNCE);
                }
                _ = async {
                    match updates_due {
                        Some(at) => tokio::time::sleep_until(at).await,
                        None => std::future::pending().await,
                    }
                } => {
                    updates_due = None;
                    let statuses = updates.borrow().clone();
                    notifier.updates(&statuses);
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn baseline(indicator: Indicator, turn: Option<&str>) -> SessionNotificationState {
        SessionNotificationState {
            indicator,
            last_completed_turn: turn.map(str::to_owned),
            fresh: true,
            dialogs: Vec::new(),
        }
    }

    #[test]
    fn a_dialog_rings_when_it_opens_and_its_turn_ending_doesnt() {
        let with = |turn, dialogs: &[&str]| SessionNotificationState {
            dialogs: dialogs.iter().map(|id| (*id).to_owned()).collect(),
            ..baseline(Indicator::None, turn)
        };
        let before = baseline(Indicator::Working, None);
        let asked = with(None, &["a"]);
        assert_eq!(asked.ping_since(&before, false), Some(Ping::Request));
        let ended = with(Some("first"), &["a"]);
        assert_eq!(ended.ping_since(&asked, false), None);
        // A second one is news; answering one isn't.
        let two = with(Some("first"), &["a", "b"]);
        assert_eq!(two.ping_since(&ended, false), Some(Ping::Request));
        assert_eq!(with(Some("first"), &["b"]).ping_since(&two, false), None);
    }

    #[test]
    fn interrupted_and_expired_activity_never_ping() {
        let working = baseline(Indicator::Working, Some("old"));
        let idle = baseline(Indicator::None, Some("old"));
        assert_eq!(idle.ping_since(&working, false), None);
        // An older host without explicit completion metadata is silent too.
        assert_eq!(
            baseline(Indicator::None, None).ping_since(&baseline(Indicator::Working, None), false),
            None
        );
    }

    #[test]
    fn a_run_error_pings_once_and_never_masquerades_as_completion() {
        let working = baseline(Indicator::Working, Some("old"));
        let errored = baseline(Indicator::Errored, Some("failed"));
        assert_eq!(errored.ping_since(&working, false), Some(Ping::Attention));
        assert_eq!(errored.ping_since(&errored, false), None);
    }

    #[test]
    fn durable_connectivity_degradation_pings_once_per_outage() {
        use halterio_proto::ConnectivityState as State;

        assert_eq!(
            connectivity_ping_since(State::Connected, State::Disabled),
            None
        );
        assert_eq!(
            connectivity_ping_since(State::Reconnecting, State::Connected),
            Some(Ping::Attention)
        );
        assert_eq!(
            connectivity_ping_since(State::Offline, State::Reconnecting),
            None
        );
        assert_eq!(
            connectivity_ping_since(State::Connected, State::Offline),
            None
        );
        assert_eq!(
            connectivity_ping_since(State::Offline, State::Connected),
            Some(Ping::Attention)
        );
    }

    #[test]
    fn ordinary_queue_completions_survive_coalesced_working_states() {
        let first = baseline(Indicator::Working, None);
        let second = baseline(Indicator::Working, Some("first"));
        assert_eq!(second.ping_since(&first, false), Some(Ping::Done));
        assert_eq!(second.ping_since(&second, false), None);
        let last = baseline(Indicator::None, Some("second"));
        assert_eq!(last.ping_since(&second, false), Some(Ping::Done));
        assert_eq!(last.ping_since(&last, false), None);
    }

    #[test]
    fn pending_send_consumes_completion_but_preserves_input_requests() {
        let before = baseline(Indicator::Working, None);
        let settled = baseline(Indicator::None, Some("first"));
        assert_eq!(settled.ping_since(&before, true), None);
        assert_eq!(settled.ping_since(&settled, false), None);
        let question = baseline(Indicator::AwaitingInput, Some("first"));
        assert_eq!(question.ping_since(&settled, true), Some(Ping::Request));
        assert_eq!(question.ping_since(&question, false), None);
    }

    #[test]
    fn stale_completion_is_consumed_without_replaying_on_a_heartbeat() {
        let before = baseline(Indicator::Working, None);
        let mut stale = baseline(Indicator::None, Some("old"));
        stale.fresh = false;
        assert_eq!(stale.ping_since(&before, false), None);
        let refreshed = baseline(Indicator::Working, Some("old"));
        assert_eq!(refreshed.ping_since(&stale, false), None);
    }

    #[test]
    fn connectivity_boot_outages_seed_silently_then_later_outages_alert() {
        use halterio_proto::ConnectivityState as State;
        let t0 = Instant::now();

        // Warm daemon: the first authoritative snapshot is already degraded.
        let mut warm = ConnectivityNotificationState::default();
        assert_eq!(warm.update(State::Disabled, false, t0), None);
        assert_eq!(warm.update(State::Offline, true, t0), None);
        assert_eq!(
            warm.update(State::Connected, true, t0 + Duration::from_secs(6)),
            None
        );
        assert_eq!(
            warm.update(State::Offline, true, t0 + Duration::from_secs(7)),
            Some(Ping::Attention)
        );

        // Cold daemon: the engine's grace initially masks the existing outage.
        let mut cold = ConnectivityNotificationState::default();
        assert_eq!(cold.update(State::Connected, true, t0), None);
        assert_eq!(
            cold.update(State::Offline, true, t0 + Duration::from_secs(4)),
            None
        );
        assert_eq!(
            cold.update(State::Connected, true, t0 + Duration::from_secs(5)),
            None
        );
        assert_eq!(
            cold.update(State::Reconnecting, true, t0 + Duration::from_secs(6)),
            Some(Ping::Attention)
        );

        // A quiet healthy boot may not publish another frame until the first
        // genuine outage; elapsed time arms that transition itself.
        let mut healthy = ConnectivityNotificationState::default();
        assert_eq!(healthy.update(State::Connected, true, t0), None);
        assert_eq!(
            healthy.update(State::Offline, true, t0 + Duration::from_secs(6)),
            Some(Ping::Attention)
        );

        // Replacing the runtime returns to bootstrap semantics even if the
        // prior runtime had already armed alerts.
        assert_eq!(
            healthy.update(State::Disabled, false, t0 + Duration::from_secs(7)),
            None
        );
        assert_eq!(
            healthy.update(State::Offline, true, t0 + Duration::from_secs(7)),
            None
        );
    }

    #[test]
    fn focus_reports_expire_and_clear() {
        let focus = ViewportFocus::default();
        let now = Instant::now();
        assert!(!focus.any_at(now));
        focus.set_at("window", true, now);
        assert!(focus.any_at(now + Duration::from_secs(10)));
        // A viewport that died focused stops holding banners back.
        assert!(!focus.any_at(now + ViewportFocus::TTL + Duration::from_secs(1)));
        focus.set_at("window", true, now);
        focus.set_at("window", false, now);
        assert!(!focus.any_at(now));
    }

    #[test]
    fn preferences_default_on_and_read_the_app_settings() {
        assert_eq!(
            Prefs::from_value(None),
            Prefs {
                enabled: true,
                background_only: true,
                agent_updates: true
            }
        );
        let value = serde_json::json!({
            "notificationsEnabled": false,
            "notificationsBackgroundOnly": false,
            "theme": "dark",
        });
        assert_eq!(
            Prefs::from_value(Some(&value)),
            Prefs {
                enabled: false,
                background_only: false,
                agent_updates: true
            }
        );
    }

    type Posted = Arc<Mutex<Vec<(String, String, Option<String>)>>>;
    /// The kind each banner was posted with (what the hook is told).
    type Kinds = Arc<Mutex<Vec<crate::notify_hook::Kind>>>;

    fn notifier(dir: &Path) -> (Notifier, Posted, ViewportFocus) {
        let (notifier, posted, focus, _) = notifier_with_kinds(dir);
        (notifier, posted, focus)
    }

    fn notifier_with_kinds(dir: &Path) -> (Notifier, Posted, ViewportFocus, Kinds) {
        let posted: Posted = Arc::default();
        let sink = posted.clone();
        let kinds = Kinds::default();
        let kind_sink = kinds.clone();
        let focus = ViewportFocus::default();
        let notifier = Notifier::new(
            dir.to_path_buf(),
            "mac".into(),
            focus.clone(),
            Box::new(move |kind, title, body, target| {
                kind_sink.lock().unwrap().push(kind);
                sink.lock()
                    .unwrap()
                    .push((title.into(), body.into(), target.map(str::to_owned)));
            }),
        );
        (notifier, posted, focus, kinds)
    }

    #[test]
    fn each_banner_tells_the_hook_what_kind_it_is() {
        use crate::notify_hook::Kind;
        let dir = tempfile::tempdir().unwrap();
        let (mut notifier, posted, _, kinds) = notifier_with_kinds(dir.path());
        let now = chrono::Utc::now();
        let chats = [chat("a", "A", None), chat("b", "B", None), chat("c", "C", None)];
        notifier.sessions(
            &["a", "b", "c"].map(|id| status_session(id, "working", Some("t1"), now)),
            &chats,
            now,
        );
        notifier.sessions(
            &[
                status_session("a", "idle", Some("t2"), now),
                status_session("b", "awaitingInput", Some("t1"), now),
                status_session("c", "errored", Some("t1"), now),
            ],
            &chats,
            now,
        );
        let t0 = Instant::now();
        notifier.connectivity(ConnectivityState::Connected, t0);
        notifier.connectivity(ConnectivityState::Offline, t0 + Duration::from_secs(6));
        notifier.updates(&[serde_json::from_value(serde_json::json!({
            "harness": "codex", "phase": "available", "latestVersion": "1.2",
        }))
        .unwrap()]);
        assert_eq!(posted.lock().unwrap().len(), 5);
        assert_eq!(
            *kinds.lock().unwrap(),
            [Kind::Done, Kind::Request, Kind::Attention, Kind::Attention, Kind::Notice]
        );
    }

    fn session(chat_id: &str, turn: Option<&str>, now: chrono::DateTime<chrono::Utc>) -> Session {
        serde_json::from_value(serde_json::json!({
            "chatId": chat_id,
            "deviceId": "mac",
            "status": "idle",
            "updatedAt": now,
            "lastCompletedTurn": turn,
        }))
        .expect("session fixture")
    }

    fn chat(id: &str, title: &str, parent: Option<&str>) -> Chat {
        let mut chat: Chat = serde_json::from_value(serde_json::json!({
            "id": id,
            "title": title,
            "deviceId": "mac",
            "archived": false,
            "cwd": null,
            "branch": null,
            "checkoutId": null,
            "config": null,
            "lastMessagePreview": null,
            "lastMessageAt": null,
            "createdAt": chrono::Utc::now(),
        }))
        .expect("chat fixture");
        chat.parent_chat_id = parent.map(str::to_owned);
        chat
    }

    #[test]
    #[ignore = "local timing probe, run with --ignored --nocapture"]
    fn measure_session_notifications() {
        let dir = tempfile::tempdir().unwrap();
        let now = chrono::Utc::now();
        for count in [20, 300, 2_000, 5_000] {
            let (mut n, posted, _) = notifier(dir.path());
            let chats: Vec<_> = (0..count)
                .map(|i| chat(&format!("thread-{i:08}"), "Session", None))
                .collect();
            let mut sessions: Vec<_> = chats
                .iter()
                .map(|c| session(&c.id, Some("first"), now))
                .collect();
            n.sessions(&sessions, &chats, now);
            for changed in [false, true] {
                let mut times = Vec::new();
                for step in 0..15 {
                    if changed {
                        sessions[count - 1].last_completed_turn = Some(format!("turn-{step}"));
                    }
                    let start = Instant::now();
                    n.sessions(&sessions, &chats, now);
                    times.push(start.elapsed());
                }
                times.sort();
                let median = times[7];
                println!("sessions={count} changed={changed} median={median:?}");
                assert_eq!(posted.lock().unwrap().len(), if changed { 15 } else { 0 });
            }
        }
    }

    #[test]
    fn a_missing_chat_advances_its_baseline_without_replaying_a_banner() {
        let dir = tempfile::tempdir().unwrap();
        let (mut notifier, posted, _) = notifier(dir.path());
        let now = chrono::Utc::now();
        let chats = [chat("a", "Build", None)];
        notifier.sessions(&[session("a", Some("t1"), now)], &chats, now);
        notifier.sessions(&[session("a", Some("t2"), now)], &[], now);
        notifier.sessions(&[session("a", Some("t2"), now)], &chats, now);
        assert!(posted.lock().unwrap().is_empty());

        notifier.sessions(&[session("a", Some("t3"), now)], &chats, now);
        assert_eq!(posted.lock().unwrap().len(), 1);
    }

    #[test]
    fn finished_runs_banner_top_level_chats_unless_focused_or_off() {
        let dir = tempfile::tempdir().unwrap();
        let (mut notifier, posted, focus) = notifier(dir.path());
        let now = chrono::Utc::now();
        let chats = [
            chat("a", "Fix the build", None),
            chat("side", "Side", Some("a")),
        ];
        // First sight seeds silently.
        notifier.sessions(
            &[
                session("a", Some("t1"), now),
                session("side", Some("s1"), now),
            ],
            &chats,
            now,
        );
        assert!(posted.lock().unwrap().is_empty());
        // A finished run on the top-level chat banners; the side chat doesn't.
        notifier.sessions(
            &[
                session("a", Some("t2"), now),
                session("side", Some("s2"), now),
            ],
            &chats,
            now,
        );
        assert_eq!(
            *posted.lock().unwrap(),
            vec![(
                "Fix the build".into(),
                "Run finished".into(),
                Some("a".into())
            )]
        );
        // A focused window holds it back (background-only is the default).
        focus.set("window", true);
        notifier.sessions(&[session("a", Some("t3"), now)], &chats, now);
        assert_eq!(posted.lock().unwrap().len(), 1);
        // Banners off: nothing, focused or not.
        focus.set("window", false);
        std::fs::write(
            dir.path().join("ui-settings.json"),
            r#"{"notificationsEnabled": false}"#,
        )
        .unwrap();
        notifier.sessions(&[session("a", Some("t4"), now)], &chats, now);
        assert_eq!(posted.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_bug_s_digest_rings_for_something_new_and_its_run_doesn_t_too() {
        use halterio_proto::hive::{HiveBug, HiveNeeds, Species};
        use halterio_proto::notify_level::{NotifyLevel, SessionNotifyLevel};
        let dir = tempfile::tempdir().unwrap();
        let (mut notifier, posted, focus) = notifier(dir.path());
        let now = chrono::Utc::now();
        let t0 = Instant::now();
        let chats = [chat("bug", "Checkout", None)];
        let preferences = |items: &[&str], member: bool| halterio_proto::SidebarPreferencesState {
            hive: member
                .then(|| HiveBug {
                    session_id: "bug".into(),
                    species: Species::Ant,
                    space_ids: vec![],
                    github_repos: vec![],
                    created_at: now,
                    pull_request_news: true,
                    paused: false,
                    held: 0,
                    purpose: None,
                    tidy_notes: false,
                    hue: None,
                    template: None,
                })
                .into_iter()
                .collect(),
            hive_needs: (!items.is_empty())
                .then(|| HiveNeeds {
                    session_id: "bug".into(),
                    items: items.iter().map(|item| (*item).to_owned()).collect(),
                    updated_at: now,
                    from: Vec::new(),
                    snoozed: Vec::new(),
                })
                .into_iter()
                .collect(),
            ..Default::default()
        };
        notifier.sessions(&[session("bug", Some("t1"), now)], &chats, now);
        assert_eq!(notifier.hive_needs(&preferences(&[], true), t0), None);

        // The lead writes its digest mid-run, then its run finishes.
        let due = notifier
            .hive_needs(&preferences(&["Pick Stripe or Adyen"], true), t0)
            .unwrap();
        notifier.sessions(&[session("bug", Some("t2"), now)], &chats, now);
        assert!(posted.lock().unwrap().is_empty(), "no Run finished");
        assert_eq!(notifier.hive_due(&[], &chats, due), None);
        assert_eq!(
            *posted.lock().unwrap(),
            vec![(
                "Checkout: 1 needs you".into(),
                "Pick Stripe or Adyen".into(),
                Some("bug".into())
            )]
        );

        // Answered: the item leaves, nothing rings; the next run rings as usual.
        assert_eq!(notifier.hive_needs(&preferences(&[], true), t0), None);
        notifier.sessions(&[session("bug", Some("t3"), now)], &chats, now);
        assert_eq!(posted.lock().unwrap().len(), 2);
        assert_eq!(posted.lock().unwrap()[1].1, "Run finished");

        // Open in a focused window: held.
        focus.set_open("w", true, OpenSession::Chat("bug".into()));
        let due = notifier
            .hive_needs(&preferences(&["Approve #412"], true), t0)
            .unwrap();
        notifier.hive_due(&[], &chats, due);
        assert_eq!(posted.lock().unwrap().len(), 2);
        focus.set("w", false);

        // Muted: held.
        notifier.levels = Box::new(|| {
            vec![SessionNotifyLevel {
                session_id: "bug".into(),
                level: NotifyLevel::Muted,
            }]
        });
        let due = notifier
            .hive_needs(&preferences(&["Approve #412", "Merge #413"], true), t0)
            .unwrap();
        notifier.hive_due(&[], &chats, due);
        assert_eq!(posted.lock().unwrap().len(), 2);
        notifier.levels = crate::notify_level::none();

        // Its own question already rang: held.
        let mut asking = session("bug", Some("t3"), now);
        asking.status = halterio_proto::SessionStatus::AwaitingInput;
        let due = notifier
            .hive_needs(&preferences(&["Approve #412", "Merge #413", "Name it"], true), t0)
            .unwrap();
        notifier.hive_due(&[asking], &chats, due);
        assert_eq!(posted.lock().unwrap().len(), 2);
    }

    #[test]
    fn a_sessions_level_keeps_its_banners_quiet() {
        use halterio_proto::notify_level::{NotifyLevel, SessionNotifyLevel};
        let dir = tempfile::tempdir().unwrap();
        let (mut notifier, posted, _) = notifier(dir.path());
        notifier.levels = Box::new(|| {
            vec![
                SessionNotifyLevel {
                    session_id: "quiet".into(),
                    level: NotifyLevel::NeedsYou,
                },
                SessionNotifyLevel {
                    session_id: "muted".into(),
                    level: NotifyLevel::Muted,
                },
            ]
        });
        let now = chrono::Utc::now();
        let chats = [
            chat("quiet", "Quiet", None),
            chat("muted", "Muted", None),
            chat("child", "Child", Some("muted")),
        ];
        let all = |turn: &str, status: &str| {
            ["quiet", "muted", "child"]
                .map(|id| status_session(id, status, Some(turn), now))
                .to_vec()
        };
        notifier.sessions(&all("t1", "idle"), &chats, now);
        // Finished runs: neither rings.
        notifier.sessions(&all("t2", "idle"), &chats, now);
        assert!(posted.lock().unwrap().is_empty());
        // A question: only "Needs you only" lets it through; the muted
        // session's side chat is muted with it.
        notifier.sessions(&all("t2", "awaitingInput"), &chats, now);
        let posted = posted.lock().unwrap();
        assert_eq!(
            posted
                .iter()
                .map(|(_, body, target)| (body.as_str(), target.as_deref()))
                .collect::<Vec<_>>(),
            [("Waiting on your input", Some("quiet"))]
        );
    }

    #[test]
    fn a_focused_window_holds_only_the_session_open_in_it() {
        let dir = tempfile::tempdir().unwrap();
        let (mut notifier, posted, focus) = notifier(dir.path());
        let now = chrono::Utc::now();
        let chats = [chat("open", "Open one", None), chat("other", "Other one", None)];
        notifier.sessions(
            &[session("open", Some("t1"), now), session("other", Some("u1"), now)],
            &chats,
            now,
        );
        focus.set_open("window", true, OpenSession::Chat("open".into()));
        // Both finish while the person reads "open": only "other" rings.
        notifier.sessions(
            &[session("open", Some("t2"), now), session("other", Some("u2"), now)],
            &chats,
            now,
        );
        let titles: Vec<String> = posted.lock().unwrap().iter().map(|p| p.0.clone()).collect();
        assert_eq!(titles, ["Other one"]);
        // The window loses focus: the open session rings too.
        focus.set_open("window", false, OpenSession::Chat("open".into()));
        notifier.sessions(&[session("open", Some("t3"), now)], &chats, now);
        assert_eq!(posted.lock().unwrap().len(), 2);
        // Nothing open in a focused window holds nothing.
        focus.set_open("window", true, OpenSession::Nothing);
        notifier.sessions(&[session("open", Some("t4"), now)], &chats, now);
        assert_eq!(posted.lock().unwrap().len(), 3);
    }

    fn status_session(
        chat_id: &str,
        status: &str,
        turn: Option<&str>,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Session {
        let mut session = session(chat_id, turn, now);
        session.status = serde_json::from_value(serde_json::json!(status)).unwrap();
        session
    }

    #[test]
    fn side_chats_banner_questions_and_failures_under_their_parent() {
        let dir = tempfile::tempdir().unwrap();
        let (mut notifier, posted, _) = notifier(dir.path());
        let now = chrono::Utc::now();
        let chats = [
            chat("lead", "Release lead", None),
            chat("tests", "Fix the tests", Some("lead")),
            chat("docs", "", Some("lead")),
            chat("orphan", "Orphan", Some("gone")),
        ];
        let seed =
            ["lead", "tests", "docs", "orphan"].map(|id| status_session(id, "working", None, now));
        notifier.sessions(&seed, &chats, now);
        // A finished side chat reports to its parent agent, not the person.
        notifier.sessions(&[session("tests", Some("t1"), now)], &chats, now);
        assert!(posted.lock().unwrap().is_empty());
        // A question and a failure do reach the person, titled under the parent.
        notifier.sessions(
            &[
                status_session("tests", "awaitingInput", Some("t1"), now),
                status_session("docs", "errored", None, now),
                status_session("orphan", "awaitingInput", None, now),
            ],
            &chats,
            now,
        );
        assert_eq!(
            *posted.lock().unwrap(),
            vec![
                (
                    "Release lead \u{203a} Fix the tests".into(),
                    "Waiting on your input".into(),
                    Some("tests".into())
                ),
                (
                    "Release lead \u{203a} Side chat".into(),
                    "Run failed".into(),
                    Some("docs".into())
                ),
                (
                    "Orphan".into(),
                    "Waiting on your input".into(),
                    Some("orphan".into())
                ),
            ]
        );
    }

    #[test]
    fn chat_ping_keeps_done_for_top_level_chats_only() {
        let top = chat("a", "A", None);
        let side = chat("b", "B", Some("a"));
        for ping in [Ping::Done, Ping::Request, Ping::Attention] {
            assert_eq!(chat_ping(&top, ping), Some(ping));
        }
        assert_eq!(chat_ping(&side, Ping::Done), None);
        assert_eq!(chat_ping(&side, Ping::Request), Some(Ping::Request));
        assert_eq!(chat_ping(&side, Ping::Attention), Some(Ping::Attention));
    }

    #[test]
    fn agent_updates_banner_once_per_release() {
        let dir = tempfile::tempdir().unwrap();
        let (mut notifier, posted, _) = notifier(dir.path());
        let status = |phase: &str, version: Option<&str>| -> HarnessUpdateStatus {
            serde_json::from_value(serde_json::json!({
                "harness": "codex",
                "phase": phase,
                "latestVersion": version,
            }))
            .expect("update fixture")
        };
        notifier.updates(&[status("available", Some("1.2"))]);
        notifier.updates(&[status("available", Some("1.2"))]);
        assert_eq!(posted.lock().unwrap().len(), 1);
        assert_eq!(
            posted.lock().unwrap()[0].2.as_deref(),
            Some(halterio_notify::AGENT_UPDATES_TARGET)
        );
        // Versionless availability re-arms after the agent reports current.
        notifier.updates(&[status("available", None)]);
        notifier.updates(&[status("current", None)]);
        notifier.updates(&[status("available", None)]);
        assert_eq!(posted.lock().unwrap().len(), 3);
    }
}
