//! A folder opened from outside the app (`crate::open_folder_link`): make it
//! a project on this device and land on its new-session canvas, as the New
//! project picker's ⌘⏎ does (`spaces.rs`, `add_space_create_on`). A link that
//! arrives while the app is still starting waits for the engine, this device
//! and the project list, so it never mints a second project for a folder
//! that already has one.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::*;
use crate::pickers::same_folder_path;
use halterio_proto::Space;

/// How often a link that came in during startup checks again, and for how
/// long, before it says why it couldn't open.
const RETRY: Duration = Duration::from_millis(250);
const WAIT: Duration = Duration::from_secs(60);

/// Why a folder link can't be opened yet, or at all.
enum NotReady {
    /// The engine, this device or the project list isn't there yet.
    Starting,
}

impl Shell {
    /// Open `path` (absolute, on this device), named by a link from outside
    /// the app, as a project. A folder that is already a project here opens
    /// at once; any other is added only after the person confirms it, since
    /// any web page can send the link (LO-8). Network folders are refused
    /// before anything touches them.
    pub(crate) fn open_folder(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if let Some(reason) = crate::open_folder_link::network_folder(&path) {
            crate::toast::error(cx, format!("Couldn’t open {}. {reason}", path.display()));
            return;
        }
        if !path.is_dir() {
            crate::toast::error(cx, format!("Couldn’t open {}. It isn’t a folder on this computer.", path.display()));
            return;
        }
        if self.existing_folder_space(&path, cx).is_some() {
            self.open_folder_confirmed(path, cx);
            return;
        }
        self.open_folder_confirm = Some(path);
        cx.notify();
    }

    /// The project already on this device for `path`, when the project
    /// list has loaded.
    fn existing_folder_space(&self, path: &Path, cx: &App) -> Option<String> {
        let state = self.state.read(cx);
        let device_id = state.local_device_id.as_deref()?;
        if !state.spaces_synced {
            return None;
        }
        let path = path.to_string_lossy();
        state
            .spaces
            .iter()
            .find(|space| space.device_id == device_id && same_folder_path(&space.path, &path))
            .map(|space| space.id.clone())
    }

    /// [`Self::open_folder`] once the person has said yes (or the folder is
    /// already a project).
    pub(crate) fn open_folder_confirmed(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.try_open_folder(&path, cx).is_ok() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let attempts = WAIT.as_millis() / RETRY.as_millis();
            for _ in 0..attempts {
                cx.background_executor().timer(RETRY).await;
                let opened = this
                    .update(cx, |shell, cx| shell.try_open_folder(&path, cx).is_ok())
                    .unwrap_or(true);
                if opened {
                    return;
                }
            }
            let _ = this.update(cx, |shell, cx| {
                let message = crate::user_error::engine_unavailable(shell.state.read(cx));
                crate::toast::error(cx, message);
            });
        })
        .detach();
    }

    /// Land in the project for `path`, creating it when there is none.
    fn try_open_folder(&mut self, path: &Path, cx: &mut Context<Self>) -> Result<(), NotReady> {
        let (engine, device_id) = {
            let state = self.state.read(cx);
            match (state.engine().cloned(), state.local_device_id.clone()) {
                (Some(engine), Some(device)) if state.spaces_synced => (engine, device),
                _ => return Err(NotReady::Starting),
            }
        };
        let path = path.to_string_lossy().into_owned();
        let existing = self
            .state
            .read(cx)
            .spaces
            .iter()
            .find(|space| space.device_id == device_id && same_folder_path(&space.path, &path))
            .map(|space| space.id.clone());
        if let Some(space_id) = existing {
            self.land_in_space(space_id, cx);
            return Ok(());
        }
        let git_detected = Path::new(&path).join(".git").exists();
        let space_id = uuid::Uuid::new_v4().to_string();
        // Optimistic echo, replaced by id when the engine's frame carries the
        // real row; rolled back if the engine refuses it.
        let space = Space {
            id: space_id.clone(),
            device_id: device_id.clone(),
            path: path.clone(),
            name: None,
            git_detected,
            git_checked_at: None,
            checkout_id: None,
            repository_id: None,
            github_repo: None,
            created_at: Utc::now(),
        };
        self.state.update(cx, |state, cx| {
            if !state.spaces.iter().any(|row| row.id == space.id) {
                state.spaces.push(space);
            }
            cx.notify();
        });
        let params = serde_json::json!({
            "op": "createSpace",
            "spaceId": space_id,
            "deviceId": device_id,
            "path": path,
            "gitDetected": git_detected,
        });
        cx.spawn(async move |this, cx| {
            let result = engine.client().call(methods::MUTATE, params).await;
            this.update(cx, |shell, cx| match result {
                Ok(_) => shell.land_in_space(space_id, cx),
                Err(err) => {
                    shell.state.update(cx, |state, cx| {
                        state.spaces.retain(|space| space.id != space_id);
                        cx.notify();
                    });
                    crate::toast::error(cx, crate::user_error::rpc("open the folder", &err));
                }
            })
            .ok();
        })
        .detach();
        Ok(())
    }
}
