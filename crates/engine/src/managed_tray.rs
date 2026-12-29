//! The background engine's icon (`halterio_tray`): the menu bar on macOS,
//! the tray on Windows. It shows while this engine runs, app or no app, so
//! there is always a visible way to quit Halterio for good. Its menu:
//!
//! - recent sessions and "New session" open the app there (through the
//!   opener the engine binary registers, [`set_opener`]);
//! - "Open Halterio" brings the app up;
//! - "Quit Halterio" tells a running app to quit (its pending
//!   `WaitEngineQuit` call returns) and then stops this engine.
//!
//! The first time the app closes while the engine stays up, a banner says
//! where Halterio went ([`ManagedTray::app_closing`]).
//!
//! It also says what this computer's agents are doing ([`activity`]): a line
//! at the top of the menu, and on macOS the pill at the notch, unless
//! Settings → Notifications turned it off ([`NOTCH_SETTING`]).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use chrono::{DateTime, Utc};
use halterio_proto::{Chat, Session, SessionStatus};
use halterio_tray::{Tray, TrayAction, TrayActivity, TrayMenu, TraySession};

/// The link that opens the app on a new session.
pub const NEW_SESSION_LINK: &str = "halterio://new-session";
/// The link that only brings the app up.
pub const OPEN_LINK: &str = "halterio://open";
/// Set to anything but empty or `0` to run the background engine without its
/// icon (tests, automation).
pub const DISABLE_ENV: &str = "HALTERIO_DISABLE_TRAY";
/// The `ui-settings.json` switch for the pill at the notch (on unless `false`).
pub const NOTCH_SETTING: &str = "notchActivity";
/// How often the menu re-reads [`NOTCH_SETTING`] and re-checks for stale
/// session rows, with nothing else changing.
const RECHECK: Duration = Duration::from_secs(2);
/// Present once the "keeps running" banner has shown.
const NOTICE_MARKER: &str = "tray-notice-shown";
/// How long a quitting engine lets `WaitEngineQuit` replies reach the app.
const QUIT_GRACE: Duration = Duration::from_millis(500);

type Opener = Box<dyn Fn(&str) + Send + Sync>;
static OPENER: OnceLock<Opener> = OnceLock::new();

/// How the icon's menu opens the app on a `halterio://` link. Set once by
/// the engine binary, before [`ManagedTray::start`].
pub fn set_opener(open: impl Fn(&str) + Send + Sync + 'static) {
    let _ = OPENER.set(Box::new(open));
}

/// Start the app, or bring it up (remote engine updates open it on macOS so
/// it starts the new engine).
pub(crate) fn open_app() {
    open(OPEN_LINK);
}

fn open(link: &str) {
    match OPENER.get() {
        Some(open) => open(link),
        None => tracing::warn!(%link, "no way to open the app from the menu bar icon"),
    }
}

/// The running icon and the quit signal its menu raises.
pub(crate) struct ManagedTray {
    /// Taken by [`Self::close`].
    tray: Mutex<Option<Tray>>,
    quit: tokio::sync::watch::Sender<bool>,
    data_dir: PathBuf,
}

impl ManagedTray {
    /// Show the icon; "Quit Halterio" ends up on `stop`. `None` where there
    /// is none (no icon on this platform, the helper missing, or
    /// [`DISABLE_ENV`]).
    pub(crate) fn start(
        data_dir: &Path,
        stop: tokio::sync::mpsc::UnboundedSender<()>,
    ) -> Option<Arc<Self>> {
        if std::env::var_os(DISABLE_ENV).is_some_and(|value| !value.is_empty() && value != "0") {
            return None;
        }
        let (quit, _) = tokio::sync::watch::channel(false);
        let raise = quit.clone();
        let tray = Tray::start(move |action| match action {
            TrayAction::OpenSession { id } => open(&halterio_notify::link(&id)),
            TrayAction::NewSession => open(NEW_SESSION_LINK),
            TrayAction::OpenApp => open(OPEN_LINK),
            TrayAction::Quit => {
                tracing::info!("quit from the menu bar icon");
                raise.send_replace(true);
                let stop = stop.clone();
                // The tray's thread, not Tokio's: wait out the grace here.
                let _ = std::thread::Builder::new()
                    .name("tray-quit".into())
                    .spawn(move || {
                        std::thread::sleep(QUIT_GRACE);
                        let _ = stop.send(());
                    });
            }
        })?;
        tracing::info!("background engine icon shown");
        Some(Arc::new(Self {
            tray: Mutex::new(Some(tray)),
            quit,
            data_dir: data_dir.to_path_buf(),
        }))
    }

    /// Resolves once "Quit Halterio" was chosen.
    pub(crate) async fn quit_requested(&self) {
        let mut quit = self.quit.subscribe();
        let _ = quit.wait_for(|quit| *quit).await;
    }

    /// Keep the menu's recent sessions and the agents' activity current
    /// until `chats` closes.
    pub(crate) fn follow(
        self: &Arc<Self>,
        mut chats: tokio::sync::watch::Receiver<Vec<Chat>>,
        mut sessions: tokio::sync::watch::Receiver<Vec<Session>>,
    ) -> tokio::task::JoinHandle<()> {
        let this = self.clone();
        tokio::spawn(async move {
            let mut shown = None;
            let mut recheck = tokio::time::interval(RECHECK);
            recheck.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                let menu = {
                    let chats = chats.borrow_and_update();
                    let sessions = sessions.borrow_and_update();
                    let mut menu = recent_menu(&chats);
                    menu.activity = activity(&chats, &sessions, Utc::now());
                    menu.activity.notch = notch_enabled(&this.data_dir);
                    menu
                };
                if shown.as_ref() != Some(&menu) {
                    if let Some(tray) = this.lock_tray().as_ref() {
                        tray.set_menu(&menu);
                    }
                    shown = Some(menu);
                }
                tokio::select! {
                    changed = chats.changed() => if changed.is_err() { break },
                    changed = sessions.changed() => if changed.is_err() { break },
                    _ = recheck.tick() => {}
                }
            }
        })
    }

    /// Remove the icon now, rather than whenever the last reference goes
    /// (Windows keeps a dead process's icon until the pointer passes over).
    pub(crate) fn close(&self) {
        let tray = self.lock_tray().take();
        drop(tray);
    }

    fn lock_tray(&self) -> std::sync::MutexGuard<'_, Option<Tray>> {
        self.tray
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The app reported it is closing (quit, or its last window closed on
    /// Windows) while this engine stays up: once per install, say where
    /// Halterio went.
    pub(crate) fn app_closing(&self) {
        let marker = self.data_dir.join(NOTICE_MARKER);
        if *self.quit.borrow() || marker.exists() {
            return;
        }
        if !crate::desktop_notify::banners_enabled(&self.data_dir) {
            return;
        }
        if let Err(err) = std::fs::write(&marker, b"") {
            // Without the marker it would show on every close.
            tracing::warn!(error = %err, "couldn't record the running notice; not showing it");
            return;
        }
        let (title, body) = halterio_tray::running_notice();
        crate::notify_hook::post(
            &self.data_dir,
            crate::notify_hook::Kind::Notice,
            title,
            body,
            None,
        );
    }
}

/// The menu for `chats`: the most recently active sessions, side chats and
/// archived ones left out.
fn recent_menu(chats: &[Chat]) -> TrayMenu {
    let mut sessions: Vec<&Chat> = chats
        .iter()
        .filter(|chat| chat.is_top_level() && !chat.archived)
        .collect();
    sessions.sort_by_key(|chat| std::cmp::Reverse(chat.last_message_at.unwrap_or(chat.created_at)));
    TrayMenu {
        sessions: sessions
            .into_iter()
            .take(halterio_tray::RECENT_SESSIONS)
            .map(|chat| TraySession {
                id: chat.id.clone(),
                title: crate::desktop_notify::banner_title(chat, chats),
            })
            .collect(),
        activity: TrayActivity::default(),
    }
}

/// What this computer's agents are doing: sessions working and sessions
/// waiting on the person, each counted once under its top-level session (a
/// side chat or a spawned worker counts as its parent). Rows gone stale (an
/// engine that died mid-turn) count nothing.
fn activity(chats: &[Chat], sessions: &[Session], now: DateTime<Utc>) -> TrayActivity {
    use std::collections::{HashMap, HashSet};
    let by_id: HashMap<&str, &Chat> = chats.iter().map(|chat| (chat.id.as_str(), chat)).collect();
    // The top-level session `id` belongs to (bounded: parent links can be
    // dangling or, in a broken doc, circular).
    let root = |id: &str| -> Option<String> {
        let mut chat = *by_id.get(id)?;
        for _ in 0..16 {
            match chat.parent_chat_id.as_deref().and_then(|p| by_id.get(p)) {
                Some(parent) => chat = parent,
                None => break,
            }
        }
        (!halterio_proto::voice::is_orchestrator_chat(&chat.id)).then(|| chat.id.clone())
    };
    let last_active = |id: &str| {
        by_id
            .get(id)
            .map(|chat| chat.last_message_at.unwrap_or(chat.created_at))
    };
    let mut working = HashSet::new();
    let mut needs_you = HashSet::new();
    for session in sessions {
        if halterio_proto::view::session_stale(session, now) {
            continue;
        }
        let Some(root) = root(&session.chat_id) else {
            continue;
        };
        match session.activity_status() {
            SessionStatus::Working => working.insert(root),
            SessionStatus::AwaitingInput => needs_you.insert(root),
            // An open dialog waits on the person after the turn too.
            SessionStatus::Idle | SessionStatus::Errored => {
                !session.open_dialogs.is_empty() && needs_you.insert(root)
            }
        };
    }
    // A session waiting on you is not also counted as working.
    working.retain(|id| !needs_you.contains(id));
    let newest = |ids: &HashSet<String>| {
        ids.iter()
            .max_by_key(|id| (last_active(id), (*id).clone()))
            .cloned()
    };
    TrayActivity {
        working: working.len() as u32,
        needs_you: needs_you.len() as u32,
        open: newest(&needs_you).or_else(|| newest(&working)),
        notch: false,
    }
}

/// Whether Settings → Notifications leaves the pill at the notch on.
fn notch_enabled(data_dir: &Path) -> bool {
    std::fs::read(data_dir.join("ui-settings.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|settings| settings.get(NOTCH_SETTING).and_then(|v| v.as_bool()))
        .unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeDelta;

    fn chat(id: &str, created_min: i64, last_min: Option<i64>) -> Chat {
        let base: DateTime<Utc> = DateTime::parse_from_rfc3339("2026-11-13T12:00:00Z")
            .unwrap()
            .to_utc();
        let mut chat: Chat = serde_json::from_value(serde_json::json!({
            "id": id,
            "deviceId": "dev",
            "archived": false,
            "createdAt": base + TimeDelta::minutes(created_min),
        }))
        .unwrap();
        chat.last_message_at = last_min.map(|m| base + TimeDelta::minutes(m));
        chat
    }

    #[test]
    fn lists_recent_top_level_sessions_newest_first() {
        let mut archived = chat("archived", 50, Some(60));
        archived.archived = true;
        let mut side = chat("side", 40, Some(70));
        side.parent_chat_id = Some("b".into());
        let mut titled = chat("b", 5, Some(30));
        titled.title = Some("Fix the build".into());
        let chats = vec![
            chat("a", 0, Some(10)),
            titled,
            chat("c", 20, None),
            archived,
            side,
        ];
        let menu = recent_menu(&chats);
        let ids: Vec<&str> = menu.sessions.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["b", "c", "a"]);
        assert_eq!(menu.sessions[0].title, "Fix the build");
        assert_eq!(menu.sessions[1].title, "New session");
    }

    fn live(chat_id: &str, status: SessionStatus, now: DateTime<Utc>) -> Session {
        serde_json::from_value(serde_json::json!({
            "chatId": chat_id,
            "deviceId": "dev",
            "status": status,
            "updatedAt": now,
        }))
        .unwrap()
    }

    #[test]
    fn activity_counts_each_session_once_and_opens_the_one_that_needs_you() {
        let now = Utc::now();
        let mut side = chat("side", 3, None);
        side.parent_chat_id = Some("a".into());
        let chats = vec![
            chat("a", 0, Some(5)),
            chat("b", 1, Some(9)),
            chat("c", 2, Some(1)),
            side,
        ];
        let sessions = vec![
            live("a", SessionStatus::Working, now),
            live("side", SessionStatus::Working, now),
            live("b", SessionStatus::Working, now),
            live("c", SessionStatus::AwaitingInput, now),
        ];
        let both = activity(&chats, &sessions, now);
        assert_eq!(both.working, 2, "a and its side chat are one session");
        assert_eq!(both.needs_you, 1);
        assert_eq!(both.open.as_deref(), Some("c"));

        let working_only = activity(&chats, &sessions[..3], now);
        assert_eq!(
            working_only.open.as_deref(),
            Some("b"),
            "the most recently active"
        );
    }

    #[test]
    fn stale_and_idle_rows_count_nothing() {
        let now = Utc::now();
        let chats = vec![chat("a", 0, None), chat("b", 0, None)];
        let sessions = vec![
            live("a", SessionStatus::Working, now - TimeDelta::minutes(5)),
            live("b", SessionStatus::Idle, now),
        ];
        let none = activity(&chats, &sessions, now);
        assert!(none.is_idle());
        assert_eq!(none.open, None);
    }

    #[test]
    fn the_notch_setting_is_on_unless_turned_off() {
        let dir = std::env::temp_dir().join(format!("halterio-notch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(notch_enabled(&dir));
        std::fs::write(dir.join("ui-settings.json"), r#"{"notchActivity":false}"#).unwrap();
        assert!(!notch_enabled(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn keeps_only_the_most_recent_few() {
        let chats: Vec<Chat> = (0..9).map(|i| chat(&i.to_string(), i, None)).collect();
        let menu = recent_menu(&chats);
        assert_eq!(menu.sessions.len(), halterio_tray::RECENT_SESSIONS);
        assert_eq!(menu.sessions[0].id, "8");
    }
}
