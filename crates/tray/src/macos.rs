//! The engine's side of the macOS menu bar icon: it starts the
//! `halterio-menubar` helper ([`crate::menubar`]) and talks to it in JSON
//! lines — the menu down its stdin, choices back up its stdout. The helper
//! quits when its stdin closes, so it never outlives the engine.
//!
//! Why a helper: an `NSApplication` checks in with Launch Services under its
//! main bundle's identity. The engine runs from inside `Halterio.app` with no
//! Info.plist of its own, so it would check in as Halterio itself, and `open -a Halterio` (the Dock,
//! Finder, a clicked banner) would activate it instead of starting the app.
//! The helper lives in `Contents/Helpers` with an embedded Info.plist of its
//! own (`LSUIElement`, `dev.halterio.app.menubar`), which Launch Services
//! keeps apart from the app.

use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Mutex;

use crate::{TrayAction, TrayMenu};

/// The helper's file name.
pub const HELPER: &str = "halterio-menubar";

pub(crate) struct Tray {
    child: Mutex<Child>,
    stdin: Mutex<Option<ChildStdin>>,
}

impl Tray {
    pub(crate) fn start(on_action: Box<dyn Fn(TrayAction) + Send + Sync>) -> Option<Tray> {
        let exe = std::env::current_exe().ok()?;
        let Some(helper) = helper_path(&exe) else {
            tracing::info!(exe = %exe.display(), "no menu bar helper beside the engine; no menu bar icon");
            return None;
        };
        let mut child = match Command::new(&helper)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => child,
            Err(err) => {
                tracing::warn!(helper = %helper.display(), error = %err, "couldn't start the menu bar helper");
                return None;
            }
        };
        let stdin = child.stdin.take();
        let stdout = child.stdout.take()?;
        let _ = std::thread::Builder::new()
            .name("menubar-actions".into())
            .spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    let Ok(line) = line else { break };
                    match serde_json::from_str::<TrayAction>(&line) {
                        Ok(action) => on_action(action),
                        Err(err) => {
                            tracing::debug!(%line, error = %err, "unreadable menu bar choice")
                        }
                    }
                }
                tracing::info!("the menu bar helper closed its output");
            });
        Some(Tray {
            child: Mutex::new(child),
            stdin: Mutex::new(stdin),
        })
    }

    pub(crate) fn set_menu(&self, menu: &TrayMenu) {
        let Ok(mut line) = serde_json::to_string(menu) else {
            return;
        };
        line.push('\n');
        let mut stdin = self
            .stdin
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(pipe) = stdin.as_mut() else {
            return;
        };
        if let Err(err) = pipe.write_all(line.as_bytes()).and_then(|()| pipe.flush()) {
            tracing::warn!(error = %err, "the menu bar helper went away");
            *stdin = None;
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        // Closing stdin ends the helper; reap it, killing one that hangs.
        self.stdin
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        let mut child = self
            .child
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for _ in 0..20 {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// The helper for the engine at `exe`: `Contents/Helpers/halterio-menubar`
/// inside a bundle — beside an engine in `Contents/Helpers`, or found from one
/// in `Contents/MacOS` (older bundles) — else beside the executable (a
/// `cargo build`).
pub fn helper_path(exe: &Path) -> Option<PathBuf> {
    let dir = exe.parent()?;
    let bundled = (dir.file_name()? == "MacOS")
        .then(|| {
            dir.parent()
                .map(|contents| contents.join("Helpers").join(HELPER))
        })
        .flatten();
    bundled
        .into_iter()
        .chain([dir.join(HELPER)])
        .find(|path| path.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_helper_in_the_bundle_or_beside_the_executable() {
        let root = std::env::temp_dir().join(format!("halterio-tray-{}", std::process::id()));
        let macos = root.join("Halterio.app/Contents/MacOS");
        let helpers = root.join("Halterio.app/Contents/Helpers");
        std::fs::create_dir_all(&macos).unwrap();
        std::fs::create_dir_all(&helpers).unwrap();
        let engine = macos.join("Halterio Engine");
        assert_eq!(helper_path(&engine), None);
        std::fs::write(helpers.join(HELPER), b"").unwrap();
        assert_eq!(helper_path(&engine), Some(helpers.join(HELPER)));
        assert_eq!(
            helper_path(&helpers.join("Halterio Engine")),
            Some(helpers.join(HELPER))
        );

        let target = root.join("target/debug");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join(HELPER), b"").unwrap();
        assert_eq!(
            helper_path(&target.join("halterio-engine")),
            Some(target.join(HELPER))
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
