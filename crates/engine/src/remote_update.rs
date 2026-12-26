//! `ApplyUpdate` from another device (the web app, a phone, another
//! computer's Settings → Devices → Updates): put this computer on the newest
//! Halterio.
//!
//! - A newer version is already installed (the app updated, its background
//!   engine hasn't restarted yet): restart into it, now.
//! - A service install (`halterio daemon`, the curl|sh installer): the
//!   updater stages, flips the symlink and restarts the service.
//! - The desktop app's background engine with the app open: the app gets the
//!   request (`WatchAppUpdateRequests`) and installs and relaunches the way
//!   its own "Restart to update" does, so the swap never lands under a
//!   running window. The engine restarts once the new app is up.
//! - The desktop app's engine with no app open: the engine installs the app
//!   it came with, then restarts into it. On macOS only the app may start the
//!   engine (Keychain attribution, see `managed::app_starts_engine`), so the
//!   engine opens the app, which starts the new engine.
//!
//! `onlyIfIdle` refuses with [`halterio_update::UPDATE_BUSY`] while a session
//! runs or a terminal runs a program, so a client can ask the person before
//! the restart stops them.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use futures::StreamExt as _;
use halterio_rpc::{RpcError, RpcReply, methods};
use serde::Deserialize;
use serde_json::{Value as Json, json};
use tokio::sync::{broadcast, oneshot};

/// How long the open app has to download (when it hasn't yet) and install.
const APP_WAIT: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ApplyParams {
    only_if_idle: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AnswerParams {
    request_id: u64,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

/// What the desktop engine registers at start: where the app stages updates,
/// whether the app runs, and how to open it.
pub struct DesktopHooks {
    pub data_dir: PathBuf,
    /// The app runs on this computer (macOS; elsewhere always false — a
    /// window there doesn't hold the files an engine install replaces).
    pub app_running: Box<dyn Fn() -> bool + Send + Sync>,
    /// Start the app (it starts the engine on macOS).
    pub open_app: Box<dyn Fn() + Send + Sync>,
}

static DESKTOP: OnceLock<DesktopHooks> = OnceLock::new();

/// Called once by the desktop app's background engine.
pub fn set_desktop(hooks: DesktopHooks) {
    let _ = DESKTOP.set(hooks);
}

/// The open app's side: requests out, answers back. One per process: the app
/// subscribes to the IPC service, whichever runtime serves it.
struct AppLink {
    requests_tx: broadcast::Sender<Json>,
    answers: Mutex<HashMap<u64, oneshot::Sender<Result<String, String>>>>,
    next: AtomicU64,
}

fn link() -> &'static AppLink {
    static LINK: OnceLock<AppLink> = OnceLock::new();
    LINK.get_or_init(|| AppLink {
        requests_tx: broadcast::channel(8).0,
        answers: Mutex::new(HashMap::new()),
        next: AtomicU64::new(1),
    })
}

fn answers() -> std::sync::MutexGuard<'static, HashMap<u64, oneshot::Sender<Result<String, String>>>>
{
    link()
        .answers
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// An app on this computer listens for update requests.
fn app_attached() -> bool {
    link().requests_tx.receiver_count() > 0
}

/// Ask the open app to install `version` and relaunch. `Ok` once it has
/// installed and is about to quit.
async fn ask_app(version: &str) -> Result<String, String> {
    let request_id = link().next.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = oneshot::channel();
    answers().insert(request_id, tx);
    let sent = link().requests_tx.send(json!({
        "requestId": request_id, "kind": "install", "version": version,
    }));
    if sent.is_err() {
        answers().remove(&request_id);
        return Err("Halterio closed on this computer before it could update".into());
    }
    let answer = tokio::time::timeout(APP_WAIT, rx).await;
    answers().remove(&request_id);
    match answer {
        Ok(Ok(answer)) => answer,
        Ok(Err(_)) => Err("Halterio closed on this computer before it answered".into()),
        Err(_) => Err("Halterio on this computer didn’t finish updating in time".into()),
    }
}

fn failed(err: impl std::fmt::Display) -> RpcError {
    RpcError::Failed(err.to_string())
}

fn reply(version: &str, how: &str) -> Result<RpcReply, RpcError> {
    RpcReply::value(&json!({ "ok": true, "version": version, "how": how }))
}

/// `ApplyUpdate`.
pub async fn apply(updater: &halterio_update::Updater, params: Json) -> Result<RpcReply, RpcError> {
    let params: ApplyParams = if params.is_object() {
        serde_json::from_value(params).map_err(|e| RpcError::BadParams(e.to_string()))?
    } else {
        ApplyParams::default()
    };
    if params.only_if_idle && updater.busy() {
        return Err(RpcError::Failed(halterio_update::UPDATE_BUSY.into()));
    }
    let desktop = DESKTOP.get().filter(|_| halterio_update::desktop_engine());

    // Already installed: only the restart is left.
    if let Some(version) = updater.restart_into_installed().map_err(failed)? {
        if let Some(desktop) = desktop
            && cfg!(target_os = "macos")
            && !(desktop.app_running)()
        {
            // The app starts the new engine; until it runs, this one serves.
            (desktop.open_app)();
        }
        return reply(&version, "restart");
    }

    let Some(desktop) = desktop else {
        let version = updater
            .apply()
            .await
            .map_err(|e| failed(format!("{e:#}")))?;
        return reply(&version, "install");
    };

    let manifest = updater
        .latest_version()
        .await
        .map_err(|e| failed(format!("{e:#}")))?;
    if !halterio_update::version_newer(&manifest, halterio_update::current_version()) {
        return Err(failed(format!(
            "already up to date ({})",
            halterio_update::current_version()
        )));
    }
    if app_attached() {
        let version = ask_app(&manifest).await.map_err(failed)?;
        // The new app relaunches; restart into it then, even if sessions run
        // (the caller asked, or asked only while idle).
        let _ = updater.restart_into_installed();
        return reply(&version, "app");
    }
    if (desktop.app_running)() {
        return Err(failed(
            "Halterio is open on this computer but didn’t take the update. Update it from its window.",
        ));
    }
    let version = updater
        .install_desktop_from_engine(&desktop.data_dir)
        .await
        .map_err(|e| failed(format!("{e:#}")))?;
    if cfg!(target_os = "macos") {
        (desktop.open_app)();
    }
    reply(&version, "install")
}

/// `WatchAppUpdateRequests` and `AnswerAppUpdateRequest`: this computer's
/// app only.
pub fn handle_app_side(method: &str, params: Json) -> Result<RpcReply, RpcError> {
    if !halterio_rpc::caller().is_local() {
        return Err(RpcError::Failed(
            "Only Halterio’s window on this computer answers these".into(),
        ));
    }
    match method {
        methods::WATCH_APP_UPDATE_REQUESTS => {
            let rx = link().requests_tx.subscribe();
            Ok(RpcReply::Stream(
                futures::stream::unfold(rx, |mut rx| async move {
                    loop {
                        match rx.recv().await {
                            Ok(item) => return Some((item, rx)),
                            Err(broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(broadcast::error::RecvError::Closed) => return None,
                        }
                    }
                })
                .boxed(),
            ))
        }
        methods::ANSWER_APP_UPDATE_REQUEST => {
            let p: AnswerParams =
                serde_json::from_value(params).map_err(|e| RpcError::BadParams(e.to_string()))?;
            if let Some(tx) = answers().remove(&p.request_id) {
                let _ = tx.send(match (p.version, p.error) {
                    (Some(version), _) => Ok(version),
                    (None, Some(error)) => Err(error),
                    (None, None) => Err("Halterio didn’t say how the update went".into()),
                });
            }
            RpcReply::value(&json!({}))
        }
        other => Err(RpcError::UnknownMethod(other.to_owned())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_app_answers_a_forwarded_update() {
        let mut stream =
            match handle_app_side(methods::WATCH_APP_UPDATE_REQUESTS, json!({})).unwrap() {
                RpcReply::Stream(stream) => stream,
                _ => panic!("a stream"),
            };
        assert!(app_attached());
        let asked = tokio::spawn(async { ask_app("9.9.9").await });
        let request = stream.next().await.unwrap();
        assert_eq!(request["kind"], "install");
        assert_eq!(request["version"], "9.9.9");
        handle_app_side(
            methods::ANSWER_APP_UPDATE_REQUEST,
            json!({ "requestId": request["requestId"], "version": "9.9.9" }),
        )
        .unwrap();
        assert_eq!(asked.await.unwrap(), Ok("9.9.9".into()));

        let asked = tokio::spawn(async { ask_app("9.9.9").await });
        let request = stream.next().await.unwrap();
        handle_app_side(
            methods::ANSWER_APP_UPDATE_REQUEST,
            json!({ "requestId": request["requestId"], "error": "unsaved files" }),
        )
        .unwrap();
        assert_eq!(asked.await.unwrap(), Err("unsaved files".into()));
    }

    #[tokio::test]
    async fn another_device_cannot_take_the_app_s_requests() {
        let peer = halterio_rpc::with_caller(halterio_rpc::Caller::Peer, async {
            handle_app_side(methods::WATCH_APP_UPDATE_REQUESTS, json!({})).is_err()
        })
        .await;
        assert!(peer);
    }

    #[test]
    fn apply_params_are_optional() {
        let p: ApplyParams = serde_json::from_value(json!({ "targetDeviceId": "x" })).unwrap();
        assert!(!p.only_if_idle);
        let p: ApplyParams = serde_json::from_value(json!({ "onlyIfIdle": true })).unwrap();
        assert!(p.only_if_idle);
    }
}
