//! What's new (docs/IMPROVEMENTS.md IM6): the first time the desktop app
//! starts on a newer version than it last ran, it shows "What’s new in
//! <version>" once, from the bundled `CHANGELOG.md`. Settings → About →
//! Release notes has the whole history.
//!
//! - [`changelog`]: the bundled changelog, its sections and the short form
//!   the dialog shows.
//! - [`seen`]: the version last covered, and the startup decision.
//! - [`release_notes`]: the history in Settings → About.
//! - The dialog itself is the shell's (`shell/whats_new.rs`).
//!
//! `HALTERIO_WHATS_NEW=<version>` shows the dialog for that version at
//! startup whatever was recorded, and dismissing it records nothing: for
//! fixtures and checking an entry by hand.

pub mod changelog;
pub mod release_notes;
pub mod seen;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{AnyElement, App, Global, IntoElement, ParentElement, Styled, Window, div};

use crate::markdown::render::{self, RenderCache, RenderOptions};
use crate::theme::Theme;
use changelog::Version;

/// Forces the dialog for a version at startup.
pub const FORCE_ENV: &str = "HALTERIO_WHATS_NEW";

/// A dialog waiting for the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub version: Version,
    /// Dismissing records the version (false when forced).
    record: bool,
}

struct WhatsNew {
    data_dir: PathBuf,
    pending: Option<Pending>,
    /// The release Settings → About should open at.
    focus: Option<Version>,
}

impl Global for WhatsNew {}

/// Decide at startup, before anything writes `ui-settings.json` (a fresh
/// install has none yet). Records the running version right away when
/// there is nothing to show.
pub fn init(data_dir: &Path, cx: &mut App) {
    let pending = startup(data_dir, std::env::var(FORCE_ENV).ok().as_deref());
    cx.set_global(WhatsNew {
        data_dir: data_dir.to_path_buf(),
        pending,
        focus: None,
    });
}

fn startup(data_dir: &Path, forced: Option<&str>) -> Option<Pending> {
    let releases = changelog::bundled();
    if let Some(forced) = forced.filter(|text| !text.trim().is_empty()) {
        let version =
            Version::parse(forced).filter(|version| changelog::entry(releases, version).is_some());
        if version.is_none() {
            tracing::warn!(version = forced, "{FORCE_ENV}: no changelog entry for it");
        }
        return version.map(|version| Pending {
            version,
            record: false,
        });
    }
    let running = Version::running();
    let existing_install = crate::settings::UiSettings::path(data_dir).exists();
    let last_seen = seen::read(data_dir);
    let has_entry = changelog::entry(releases, &running).is_some();
    match seen::decide(last_seen.as_deref(), existing_install, &running, has_entry) {
        seen::Startup::Show(version) => Some(Pending {
            version,
            record: true,
        }),
        seen::Startup::Record(version) => {
            if let Err(err) = seen::write(data_dir, &version) {
                tracing::warn!(error = %err, "couldn't record the what's-new version");
            }
            None
        }
        seen::Startup::Nothing => None,
    }
}

/// The dialog to show, once: the first window takes it.
pub fn take_pending(cx: &mut App) -> Option<Pending> {
    cx.try_global::<WhatsNew>()?;
    cx.global_mut::<WhatsNew>().pending.take()
}

/// The dialog was dismissed (closed, or "Read the full notes"): record its
/// version so it doesn't show again.
pub fn dismissed(pending: &Pending, cx: &App) {
    if !pending.record {
        return;
    }
    let Some(store) = cx.try_global::<WhatsNew>() else {
        return;
    };
    if let Err(err) = seen::write(&store.data_dir, &pending.version) {
        // It shows again on the next start; nothing else is lost.
        tracing::warn!(error = %err, "couldn't record the what's-new version");
    }
}

/// Open Settings → About's release notes at `version` the next time they
/// render.
pub fn focus_release_notes(version: Version, cx: &mut App) {
    if cx.try_global::<WhatsNew>().is_none() {
        cx.set_global(WhatsNew {
            data_dir: PathBuf::new(),
            pending: None,
            focus: None,
        });
    }
    cx.global_mut::<WhatsNew>().focus = Some(version);
}

pub(crate) fn take_focus(cx: &mut App) -> Option<Version> {
    cx.try_global::<WhatsNew>()?;
    cx.global_mut::<WhatsNew>().focus.take()
}

/// The parsed short form for the dialog.
pub fn dialog_markdown(version: &Version) -> Option<crate::markdown::BlockTree> {
    let release = changelog::entry(changelog::bundled(), version)?;
    Some(crate::markdown::parse_full(&release.short_markdown()))
}

/// Changelog Markdown through the app's renderer. `key` names the surface
/// for text selection and the shaping cache; links stay links only when
/// they are absolute (the changelog's relative ones were made plain).
pub(crate) fn render_markdown(
    tree: &crate::markdown::BlockTree,
    key: &str,
    cache: &Rc<RefCell<RenderCache>>,
    theme: &Theme,
    window: &Window,
) -> AnyElement {
    let scope = format!("md-preview-{key}|");
    let mut options = RenderOptions::settled(format!("{scope}body").into());
    options.cache = Some(cache.clone());
    div()
        .relative()
        .child(render::selection_surface_reset(scope))
        .child(render::render_tree(tree, &options, theme, window, &|_| {
            None
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_forced_version_shows_without_recording() {
        let dir = tempfile::tempdir().unwrap();
        let pending = startup(dir.path(), Some("0.6.0")).unwrap();
        assert_eq!(pending.version.to_string(), "0.6.0");
        assert!(!pending.record);
        assert_eq!(seen::read(dir.path()), None);
        // A version without an entry shows nothing.
        assert_eq!(startup(dir.path(), Some("0.0.9")), None);
    }

    #[test]
    fn a_fresh_data_directory_records_the_running_version() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(startup(dir.path(), None), None);
        assert_eq!(
            seen::read(dir.path()).as_deref(),
            Some(env!("CARGO_PKG_VERSION"))
        );
        // The next start on the same version shows nothing either.
        std::fs::write(crate::settings::UiSettings::path(dir.path()), "{}").unwrap();
        assert_eq!(startup(dir.path(), None), None);
    }

    #[test]
    fn an_existing_install_without_a_record_is_an_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(crate::settings::UiSettings::path(dir.path()), "{}").unwrap();
        let running = Version::running();
        let has_entry = changelog::entry(changelog::bundled(), &running).is_some();
        let pending = startup(dir.path(), None);
        assert_eq!(pending.is_some(), has_entry);
        if let Some(pending) = pending {
            assert!(pending.record);
            assert_eq!(pending.version, running);
            // Nothing is written until it's dismissed.
            assert_eq!(seen::read(dir.path()), None);
        }
    }

    #[test]
    fn the_dialog_markdown_is_the_short_form() {
        let tree = dialog_markdown(&Version::parse("0.6.0").unwrap()).unwrap();
        assert!(!tree.blocks.is_empty());
        assert!(dialog_markdown(&Version::parse("0.0.9").unwrap()).is_none());
    }
}
