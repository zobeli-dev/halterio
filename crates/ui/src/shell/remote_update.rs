//! Another device's `ApplyUpdate`, for this open app (remote engine updates,
//! `halterio_engine::remote_update`). The background engine can't replace the
//! app under a running window, so it hands the request here: this app
//! downloads the release if it hasn't yet, installs it the way "Restart to
//! update" does, answers, and quits into the new version. The engine then
//! restarts into it as well.
//!
//! Unsaved file edits hold it back (the answer says so), as they hold back
//! "Restart to update". One watcher per app, not per window.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{App, AsyncApp, Entity};
use halterio_rpc::methods;
use serde_json::{Value as Json, json};

use super::Shell;
use crate::app_update::{AppUpdate, RemoteStep};
use crate::state::AppState;

/// How often a waiting request looks at the download again.
const STEP: Duration = Duration::from_millis(500);
/// Less than the engine's wait, so the engine hears why.
const GIVE_UP: Duration = Duration::from_secs(9 * 60);
/// Between attempts to open the request stream.
const RETRY: Duration = Duration::from_secs(3);

/// Start following the engine's update requests. Call once at boot.
pub(crate) fn init(state: Entity<AppState>, cx: &mut App) {
    cx.spawn(async move |cx| {
        loop {
            let engine = cx.update(|cx| state.read(cx).engine().cloned());
            // An older engine (or a test double) never sends these.
            let engine = engine.filter(|engine| {
                engine
                    .engine_info()
                    .supports(halterio_proto::capabilities::APP_UPDATE_REQUESTS_V1)
            });
            if let Some(engine) = engine
                && let Ok(mut requests) = engine
                    .client()
                    .subscribe_checked(methods::WATCH_APP_UPDATE_REQUESTS, json!({}))
                    .await
            {
                while let Some(request) = requests.recv().await {
                    let outcome = install(&request, cx).await;
                    let mut answer = match &outcome {
                        Ok(version) => json!({ "version": version }),
                        Err(error) => json!({ "error": error }),
                    };
                    answer["requestId"] = request["requestId"].clone();
                    let _ = engine
                        .client()
                        .call(methods::ANSWER_APP_UPDATE_REQUEST, answer)
                        .await;
                    if outcome.is_ok() {
                        tracing::info!("installed an update another device asked for; restarting");
                        cx.update(crate::app_menus::quit_after_save);
                        return;
                    }
                }
            }
            cx.background_executor().timer(RETRY).await;
        }
    })
    .detach();
}

/// Get `request["version"]` staged and installed. `Ok` with the version once
/// the swap is done and the relaunch armed: the caller quits.
async fn install(request: &Json, cx: &mut AsyncApp) -> Result<String, String> {
    if request["kind"] != "install" {
        return Err("Halterio didn’t understand the request".into());
    }
    let wanted = request["version"].as_str().unwrap_or_default().to_owned();
    let Some(update) = cx.update(|cx| AppUpdate::global(cx)) else {
        return Err("This copy of Halterio doesn’t update itself".into());
    };
    tracing::info!(%wanted, "another device asked this app to update");
    let deadline = Instant::now() + GIVE_UP;
    let mut started = false;
    let staged: PathBuf = loop {
        let step = cx.update(|cx| {
            update.update(cx, |update, cx| {
                update.remote_install_step(&wanted, started, cx)
            })
        });
        match step {
            RemoteStep::Ready(staged) => break staged,
            RemoteStep::Downloading => started = true,
            RemoteStep::Wait => {}
            RemoteStep::Fail(message) => return Err(message),
        }
        if Instant::now() >= deadline {
            return Err("Halterio couldn’t download the update in time".into());
        }
        cx.background_executor().timer(STEP).await;
    };
    cx.update(|cx| {
        let unsaved = cx
            .windows()
            .into_iter()
            .filter_map(|window| window.downcast::<Shell>())
            .filter_map(|window| window.read(cx).ok().map(|shell| shell.has_unsaved_files(cx)))
            .any(|unsaved| unsaved);
        if unsaved {
            return Err(
                "A file has unsaved changes in Halterio on this computer. Save or close it there, then update."
                    .to_string(),
            );
        }
        update
            .update(cx, |update, cx| update.install_for_restart(&staged, cx))
            .map_err(|err| crate::user_error::describe("install the update", err))
    })?;
    Ok(wanted)
}
