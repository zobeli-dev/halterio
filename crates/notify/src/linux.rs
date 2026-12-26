//! Linux desktop integration over the session D-Bus:
//!
//! - banners through `org.freedesktop.Notifications` with a `default`
//!   action, so clicking one opens its chat ([`super::on_click`]);
//! - the Needs you count through the `com.canonical.Unity.LauncherEntry`
//!   signal, which KDE Plasma, Unity, elementary's dock and GNOME with
//!   Dash to Dock (Ubuntu Dock) or Dash to Panel draw on the launcher icon.
//!
//! Without a session bus, banners fall back to `notify-send` (no click) and
//! the count is reported unsupported, so Settings hides its switch.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock, mpsc};

use zbus::blocking::{Connection, MessageIterator};
use zbus::message::Type as MessageType;
use zbus::zvariant::{OwnedValue, Value};

const NOTIFICATIONS: &str = "org.freedesktop.Notifications";
const NOTIFICATIONS_PATH: &str = "/org/freedesktop/Notifications";

/// The app's desktop-entry id: the window's `app_id` and the installed
/// `halterio.desktop` (dist/halterio.desktop).
const DESKTOP_ID: &str = "halterio";

/// GNOME Shell extensions that draw LauncherEntry counts on their dock.
const COUNTING_DOCKS: [&str; 3] = [
    "ubuntu-dock@ubuntu.com",
    "dash-to-dock@micxgx.gmail.com",
    "dash-to-panel@jderose9.github.com",
];

/// The session bus, connected on first use; `None` without one.
fn connection() -> Option<&'static Connection> {
    static CONNECTION: OnceLock<Option<Connection>> = OnceLock::new();
    CONNECTION
        .get_or_init(|| match Connection::session() {
            Ok(connection) => Some(connection),
            Err(err) => {
                tracing::debug!(error = %err, "no D-Bus session bus");
                None
            }
        })
        .as_ref()
}

/// Banners this process posted that a click should open, by server id.
fn targets() -> &'static Mutex<HashMap<u32, String>> {
    static TARGETS: OnceLock<Mutex<HashMap<u32, String>>> = OnceLock::new();
    TARGETS.get_or_init(Default::default)
}

/// Subscribe to the server's `ActionInvoked` and `NotificationClosed` once,
/// before the first banner, so no click can arrive unheard.
fn listen(connection: &'static Connection) -> bool {
    static LISTENING: OnceLock<bool> = OnceLock::new();
    *LISTENING.get_or_init(|| {
        let rule = zbus::MatchRule::builder()
            .msg_type(MessageType::Signal)
            .interface(NOTIFICATIONS)
            .and_then(|rule| rule.path(NOTIFICATIONS_PATH))
            .map(|rule| rule.build());
        let messages = match rule
            .and_then(|rule| MessageIterator::for_match_rule(rule, connection, Some(64)))
        {
            Ok(messages) => messages,
            Err(err) => {
                tracing::debug!(error = %err, "couldn't watch notification clicks");
                return false;
            }
        };
        std::thread::Builder::new()
            .name("notify-dbus".into())
            .spawn(move || {
                for message in messages.flatten() {
                    let header = message.header();
                    let body = message.body();
                    match header.member().map(|member| member.as_str()) {
                        Some("ActionInvoked") => {
                            let Ok((id, _action)) = body.deserialize::<(u32, String)>() else {
                                continue;
                            };
                            let target = lock(targets()).remove(&id);
                            if let Some(target) = target {
                                super::clicked(target);
                            }
                        }
                        Some("NotificationClosed") => {
                            if let Ok((id, _reason)) = body.deserialize::<(u32, u32)>() {
                                lock(targets()).remove(&id);
                            }
                        }
                        _ => {}
                    }
                }
            })
            .is_ok()
    })
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Post through the notification server; false when there is no session bus
/// or no server, so the caller falls back to `notify-send`. Blocking.
pub(super) fn post(title: &str, body: &str, target: Option<&str>) -> bool {
    let Some(connection) = connection() else {
        return false;
    };
    // A target needs a click handler; without one the banner still posts.
    let clickable = target.is_some() && listen(connection);
    let actions: Vec<&str> = if clickable {
        vec!["default", "Open"]
    } else {
        Vec::new()
    };
    let mut hints: HashMap<&str, Value<'_>> = HashMap::new();
    hints.insert("desktop-entry", Value::from(DESKTOP_ID));
    let reply = connection.call_method(
        Some(NOTIFICATIONS),
        NOTIFICATIONS_PATH,
        Some(NOTIFICATIONS),
        "Notify",
        &(
            "Halterio",
            0u32,
            DESKTOP_ID,
            title,
            body,
            actions,
            hints,
            -1i32,
        ),
    );
    let id = match reply.and_then(|reply| reply.body().deserialize::<u32>()) {
        Ok(id) => id,
        Err(err) => {
            tracing::debug!(error = %err, "notification server unavailable");
            return false;
        }
    };
    if clickable && let Some(target) = target {
        lock(targets()).insert(id, target.to_owned());
    }
    true
}

/// Show `count` on the launcher icon; 0 clears it. Updates go through one
/// worker in order, so a quick 1 → 0 never lands as 1.
pub(super) fn set_badge(count: usize) {
    static WORKER: OnceLock<Mutex<mpsc::Sender<usize>>> = OnceLock::new();
    // Start the support check now: Settings reads it later.
    let _ = badge_supported();
    let sender = WORKER.get_or_init(|| {
        let (sender, receiver) = mpsc::channel::<usize>();
        let _ = std::thread::Builder::new()
            .name("notify-launcher".into())
            .spawn(move || {
                while let Ok(mut count) = receiver.recv() {
                    // Only the latest count matters.
                    while let Ok(next) = receiver.try_recv() {
                        count = next;
                    }
                    emit_launcher_count(count);
                }
            });
        Mutex::new(sender)
    });
    let _ = lock(sender).send(count);
}

fn emit_launcher_count(count: usize) {
    let Some(connection) = connection() else {
        return;
    };
    let result = connection.emit_signal(
        None::<&str>,
        "/com/canonical/unity/launcherentry/halterio",
        "com.canonical.Unity.LauncherEntry",
        "Update",
        &(launcher_uri(), launcher_properties(count)),
    );
    if let Err(err) = result {
        tracing::debug!(error = %err, "couldn't update the launcher count");
    }
}

fn launcher_uri() -> String {
    format!("application://{DESKTOP_ID}.desktop")
}

fn launcher_properties(count: usize) -> HashMap<&'static str, Value<'static>> {
    HashMap::from([
        ("count", Value::from(count.min(i64::MAX as usize) as i64)),
        ("count-visible", Value::from(count > 0)),
    ])
}

const UNKNOWN: u8 = 0;
const CHECKING: u8 = 1;
const UNSUPPORTED: u8 = 2;
const SUPPORTED: u8 = 3;

/// Whether this desktop draws the launcher count. Checked once in the
/// background (it asks GNOME Shell over D-Bus); false until known.
pub(super) fn badge_supported() -> bool {
    static STATE: AtomicU8 = AtomicU8::new(UNKNOWN);
    if STATE
        .compare_exchange(UNKNOWN, CHECKING, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
    {
        let spawned = std::thread::Builder::new()
            .name("notify-launcher-check".into())
            .spawn(|| {
                let supported = detect_badge_support();
                tracing::debug!(supported, "launcher count support");
                STATE.store(
                    if supported { SUPPORTED } else { UNSUPPORTED },
                    Ordering::SeqCst,
                );
            });
        if spawned.is_err() {
            STATE.store(UNSUPPORTED, Ordering::SeqCst);
        }
    }
    STATE.load(Ordering::SeqCst) == SUPPORTED
}

fn detect_badge_support() -> bool {
    // Docks match the signal's app URI to an installed desktop entry.
    if !desktop_entry_installed(&data_dirs()) {
        return false;
    }
    let Some(connection) = connection() else {
        return false;
    };
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    launcher_counts(&desktop, |uuid| gnome_extension_active(connection, uuid))
}

/// Whether the desktop named by `XDG_CURRENT_DESKTOP` draws LauncherEntry
/// counts. GNOME draws none itself; its docks do, if one is running.
fn launcher_counts(current_desktop: &str, extension_active: impl Fn(&str) -> bool) -> bool {
    let names: Vec<String> = current_desktop
        .split(':')
        .map(|name| name.trim().to_ascii_lowercase())
        .collect();
    if names
        .iter()
        .any(|name| matches!(name.as_str(), "kde" | "unity" | "pantheon"))
    {
        return true;
    }
    if names.iter().any(|name| name == "gnome" || name == "ubuntu") {
        return COUNTING_DOCKS.iter().any(|uuid| extension_active(uuid));
    }
    false
}

/// `org.gnome.Shell.Extensions.GetExtensionInfo`: state 1 is enabled
/// (`ENABLED` before GNOME 46, `ACTIVE` since).
fn gnome_extension_active(connection: &Connection, uuid: &str) -> bool {
    let reply = connection.call_method(
        Some("org.gnome.Shell"),
        "/org/gnome/Shell",
        Some("org.gnome.Shell.Extensions"),
        "GetExtensionInfo",
        &(uuid,),
    );
    let Ok(info) =
        reply.and_then(|reply| reply.body().deserialize::<HashMap<String, OwnedValue>>())
    else {
        return false;
    };
    info.get("state")
        .and_then(|state| f64::try_from(state).ok())
        .is_some_and(|state| state == 1.0)
}

/// `$XDG_DATA_HOME` then `$XDG_DATA_DIRS`, with the spec's defaults.
fn data_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("XDG_DATA_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| Path::new(&home).join(".local/share")));
    let system = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    home.into_iter()
        .chain(system.split(':').filter(|dir| !dir.is_empty()).map(PathBuf::from))
        .collect()
}

fn desktop_entry_installed(data_dirs: &[PathBuf]) -> bool {
    data_dirs.iter().any(|dir| {
        dir.join("applications")
            .join(format!("{DESKTOP_ID}.desktop"))
            .is_file()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_show_on_desktops_whose_launcher_draws_them() {
        let none = |_: &str| false;
        assert!(launcher_counts("KDE", none));
        assert!(launcher_counts("Unity", none));
        assert!(launcher_counts("Pantheon", none));
        assert!(!launcher_counts("XFCE", none));
        assert!(!launcher_counts("sway", none));
        assert!(!launcher_counts("", none));
        // GNOME only with a dock extension that draws them.
        assert!(!launcher_counts("GNOME", none));
        assert!(!launcher_counts("ubuntu:GNOME", none));
        assert!(launcher_counts("ubuntu:GNOME", |uuid| uuid == "ubuntu-dock@ubuntu.com"));
        assert!(launcher_counts("GNOME", |uuid| {
            uuid == "dash-to-dock@micxgx.gmail.com"
        }));
    }

    #[test]
    fn the_count_signal_names_the_desktop_entry() {
        assert_eq!(launcher_uri(), "application://halterio.desktop");
        let shown = launcher_properties(3);
        assert_eq!(shown["count"], Value::from(3i64));
        assert_eq!(shown["count-visible"], Value::from(true));
        assert_eq!(launcher_properties(0)["count-visible"], Value::from(false));
    }

    #[test]
    fn the_desktop_entry_is_found_in_any_data_dir() {
        let root = std::env::temp_dir().join(format!("halterio-notify-xdg-{}", std::process::id()));
        let (home, system) = (root.join("home"), root.join("system"));
        std::fs::create_dir_all(system.join("applications")).unwrap();
        assert!(!desktop_entry_installed(&[home.clone(), system.clone()]));
        std::fs::write(system.join("applications/halterio.desktop"), "[Desktop Entry]\n").unwrap();
        assert!(desktop_entry_installed(&[home, system]));
        let _ = std::fs::remove_dir_all(root);
    }
}
