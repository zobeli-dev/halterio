//! The background engine's icon: in the macOS menu bar, in the Windows
//! notification area ("tray"). It shows while the engine runs — with the
//! app closed too, when other devices can still use this computer — and its
//! menu reopens recent sessions, starts a new one, opens the app, and quits
//! Halterio for good (the engine with it).
//!
//! - macOS: a status item needs an `NSApplication`, and the engine can't be
//!   one: it lives in the app bundle with no Info.plist of its own, so Launch
//!   Services would take it for the app itself, and opening Halterio (Dock, Finder, a
//!   clicked banner's `open -a`) would only activate the engine. The engine
//!   starts the small `halterio-menubar` helper instead, from
//!   `Contents/Helpers` with an identity of its own (`macos.rs`,
//!   `menubar.rs`), and talks to it over its stdin and stdout.
//! - Windows: the engine shows the icon itself, from a thread of its own
//!   (`windows.rs`).
//! - Elsewhere: nothing yet ([`Tray::start`] returns `None`).
//!
//! While sessions work, the menu says so in its first line, and on macOS a
//! small black pill grows out of the notch (`notch.rs`): the mark on the left,
//! the working wings on the right ([`TrayActivity`]).

use serde::{Deserialize, Serialize};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub mod menubar;
#[cfg(target_os = "macos")]
mod notch;
#[cfg(all(target_os = "macos", feature = "notch-fixture"))]
pub use notch::capture_fixture as capture_notch_fixture;
mod pill;
#[cfg(windows)]
mod windows;

/// How many recent sessions the menu lists.
pub const RECENT_SESSIONS: usize = 5;

/// What the menu shows besides its fixed items.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayMenu {
    /// The most recent sessions, newest first; at most [`RECENT_SESSIONS`].
    pub sessions: Vec<TraySession>,
    /// What this computer's agents are doing now.
    #[serde(default)]
    pub activity: TrayActivity,
}

/// What this computer's agents are doing: the menu's first line, and on
/// macOS the pill at the notch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayActivity {
    /// Sessions with an agent working.
    pub working: u32,
    /// Sessions waiting on the person (a question, an approval).
    pub needs_you: u32,
    /// The session a click on the pill opens: one that needs you first, else
    /// the most recently active working one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<String>,
    /// Show the pill at the notch (Settings → Notifications).
    #[serde(default)]
    pub notch: bool,
}

impl TrayActivity {
    /// Nothing to show: no agent working, nothing waiting.
    pub fn is_idle(&self) -> bool {
        self.working == 0 && self.needs_you == 0
    }

    /// "2 sessions working · 1 needs you"; `None` when idle.
    pub fn summary(&self) -> Option<String> {
        let mut parts = Vec::new();
        match self.working {
            0 => {}
            1 => parts.push("1 session working".to_owned()),
            n => parts.push(format!("{n} sessions working")),
        }
        if self.needs_you > 0 {
            parts.push(format!("{} needs you", self.needs_you));
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraySession {
    pub id: String,
    pub title: String,
}

/// A menu choice, for the engine to carry out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum TrayAction {
    /// Open the app on this session.
    OpenSession { id: String },
    /// Open the app on a new session.
    NewSession,
    /// Bring the app up (Windows: a click on the icon).
    OpenApp,
    /// Quit Halterio: the app, and the engine with it.
    Quit,
}

/// One entry of the rendered menu. Both platforms build their native menu
/// from [`menu_items`], so they list the same things in the same order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuItem {
    Action {
        label: String,
        action: TrayAction,
    },
    /// Greyed-out text ("No recent sessions").
    Disabled(String),
    Separator,
}

/// The menu for `menu`. macOS menus keep Title Case; Windows uses sentence
/// case like the rest of the app.
pub fn menu_items(menu: &TrayMenu, title_case: bool) -> Vec<MenuItem> {
    let label = |sentence: &'static str, title: &'static str| {
        if title_case { title } else { sentence }.to_owned()
    };
    let mut items = Vec::with_capacity(menu.sessions.len() + 8);
    if let Some(summary) = menu.activity.summary() {
        items.push(MenuItem::Disabled(summary));
        items.push(MenuItem::Separator);
    }
    if menu.sessions.is_empty() {
        items.push(MenuItem::Disabled(label(
            "No recent sessions",
            "No Recent Sessions",
        )));
    }
    for session in menu.sessions.iter().take(RECENT_SESSIONS) {
        items.push(MenuItem::Action {
            label: menu_label(&session.title),
            action: TrayAction::OpenSession {
                id: session.id.clone(),
            },
        });
    }
    items.push(MenuItem::Separator);
    items.push(MenuItem::Action {
        label: label("New session", "New Session"),
        action: TrayAction::NewSession,
    });
    items.push(MenuItem::Action {
        label: "Open Halterio".into(),
        action: TrayAction::OpenApp,
    });
    items.push(MenuItem::Separator);
    items.push(MenuItem::Action {
        label: "Quit Halterio".into(),
        action: TrayAction::Quit,
    });
    items
}

/// A session title as a menu label: one line, at most 48 characters.
fn menu_label(title: &str) -> String {
    const MAX: usize = 48;
    let line = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= MAX {
        return line;
    }
    let mut short: String = line.chars().take(MAX - 1).collect();
    short.truncate(short.trim_end().len());
    short.push('…');
    short
}

/// The engine's icon while this value lives. Dropping it removes the icon.
pub struct Tray {
    #[cfg(target_os = "macos")]
    inner: macos::Tray,
    #[cfg(windows)]
    inner: windows::Tray,
}

impl Tray {
    /// Show the icon. `on_action` runs, on a thread of the tray's own, for
    /// each menu choice. `None` where there is no icon to show (another
    /// platform; on macOS, no helper beside this executable).
    pub fn start(on_action: impl Fn(TrayAction) + Send + Sync + 'static) -> Option<Tray> {
        #[cfg(target_os = "macos")]
        {
            macos::Tray::start(Box::new(on_action)).map(|inner| Tray { inner })
        }
        #[cfg(windows)]
        {
            windows::Tray::start(Box::new(on_action)).map(|inner| Tray { inner })
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = on_action;
            None
        }
    }

    /// Replace what the menu lists (and, on macOS, what the notch shows).
    pub fn set_menu(&self, menu: &TrayMenu) {
        #[cfg(any(target_os = "macos", windows))]
        self.inner.set_menu(menu);
        #[cfg(not(any(target_os = "macos", windows)))]
        let _ = menu;
    }
}

/// The text of a "keeps running" notice: where the icon lives, said the way
/// each platform names it.
pub fn running_notice() -> (&'static str, &'static str) {
    if cfg!(target_os = "macos") {
        (
            "Halterio keeps running in the menu bar",
            "Sessions keep going, and your other devices can still use this computer. Quit from the menu bar icon.",
        )
    } else {
        (
            "Halterio keeps running in the tray",
            "Sessions keep going, and your other devices can still use this computer. Quit from the tray icon.",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, title: &str) -> TraySession {
        TraySession {
            id: id.into(),
            title: title.into(),
        }
    }

    #[test]
    fn empty_menu_says_so_and_keeps_its_fixed_items() {
        let items = menu_items(&TrayMenu::default(), false);
        assert_eq!(
            items,
            vec![
                MenuItem::Disabled("No recent sessions".into()),
                MenuItem::Separator,
                MenuItem::Action {
                    label: "New session".into(),
                    action: TrayAction::NewSession
                },
                MenuItem::Action {
                    label: "Open Halterio".into(),
                    action: TrayAction::OpenApp
                },
                MenuItem::Separator,
                MenuItem::Action {
                    label: "Quit Halterio".into(),
                    action: TrayAction::Quit
                },
            ]
        );
    }

    #[test]
    fn sessions_come_first_and_macos_uses_title_case() {
        let menu = TrayMenu {
            sessions: vec![session("a", "Fix the build"), session("b", "Tray icon")],
            ..TrayMenu::default()
        };
        let items = menu_items(&menu, true);
        assert_eq!(
            items[0],
            MenuItem::Action {
                label: "Fix the build".into(),
                action: TrayAction::OpenSession { id: "a".into() }
            }
        );
        assert!(matches!(&items[1], MenuItem::Action { label, .. } if label == "Tray icon"));
        assert!(
            items.iter().any(
                |item| matches!(item, MenuItem::Action { label, .. } if label == "New Session")
            )
        );
        assert!(
            !items
                .iter()
                .any(|item| matches!(item, MenuItem::Disabled(_)))
        );
    }

    #[test]
    fn at_most_five_sessions_are_listed() {
        let menu = TrayMenu {
            sessions: (0..8).map(|i| session(&i.to_string(), "s")).collect(),
            ..TrayMenu::default()
        };
        let listed = menu_items(&menu, false)
            .into_iter()
            .filter(|item| {
                matches!(
                    item,
                    MenuItem::Action {
                        action: TrayAction::OpenSession { .. },
                        ..
                    }
                )
            })
            .count();
        assert_eq!(listed, RECENT_SESSIONS);
    }

    #[test]
    fn activity_leads_the_menu_while_agents_work() {
        let mut menu = TrayMenu::default();
        assert_eq!(menu.activity.summary(), None);
        menu.activity = TrayActivity {
            working: 2,
            needs_you: 1,
            ..TrayActivity::default()
        };
        let items = menu_items(&menu, true);
        assert_eq!(
            items[0],
            MenuItem::Disabled("2 sessions working · 1 needs you".into())
        );
        assert_eq!(items[1], MenuItem::Separator);
        menu.activity.working = 1;
        menu.activity.needs_you = 0;
        assert_eq!(
            menu.activity.summary().as_deref(),
            Some("1 session working")
        );
    }

    #[test]
    fn a_menu_from_an_older_engine_reads_as_idle() {
        let menu: TrayMenu = serde_json::from_str(r#"{"sessions":[]}"#).unwrap();
        assert!(menu.activity.is_idle());
        assert!(!menu.activity.notch);
    }

    #[test]
    fn long_and_multiline_titles_fit_one_line() {
        assert_eq!(menu_label("two\nlines  here"), "two lines here");
        let long = "a".repeat(80);
        let label = menu_label(&long);
        assert_eq!(label.chars().count(), 48);
        assert!(label.ends_with('…'));
    }

    #[test]
    fn actions_round_trip_as_json_lines() {
        for action in [
            TrayAction::OpenSession { id: "x".into() },
            TrayAction::NewSession,
            TrayAction::OpenApp,
            TrayAction::Quit,
        ] {
            let line = serde_json::to_string(&action).unwrap();
            assert!(!line.contains('\n'));
            assert_eq!(serde_json::from_str::<TrayAction>(&line).unwrap(), action);
        }
        assert_eq!(
            serde_json::to_string(&TrayAction::Quit).unwrap(),
            r#"{"action":"quit"}"#
        );
    }
}
