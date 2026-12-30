//! Computer Use RPCs (`crate::computer_use`). Local only: not in
//! `forwardable`, and the device-room relay refuses them
//! (`computer_use::refuse_over_relay`).

use super::*;
use crate::computer_use::apps::AppActionRequest;
use crate::computer_use::{self, ActionRequest, ComputerUseError, ComputerUseView};

pub(super) use crate::computer_use::is_method as handles;

#[derive(Deserialize)]
struct SetEnabledParams {
    enabled: bool,
}

#[derive(Deserialize, Default)]
struct LookParams {
    #[serde(default)]
    caller: Option<String>,
}

#[derive(Deserialize)]
struct AppParams {
    #[serde(default)]
    caller: Option<String>,
    app: String,
}

#[derive(Deserialize)]
struct AppActParams {
    #[serde(default)]
    caller: Option<String>,
    app: String,
    action: AppActionRequest,
}

#[derive(Deserialize)]
struct DesktopParams {
    #[serde(default)]
    caller: Option<String>,
    request: serde_json::Value,
}

#[derive(Deserialize)]
struct ActParams {
    #[serde(default)]
    caller: Option<String>,
    #[serde(default)]
    frame: Option<u64>,
    action: ActionRequest,
}

fn failed(error: ComputerUseError) -> RpcError {
    RpcError::Failed(error.to_string())
}

/// Also re-reads the OS permissions, which the user grants outside Halterio;
/// a change reaches `WatchComputerUse` too.
fn status() -> ComputerUseView {
    computer_use::service().refresh_permissions();
    ComputerUseView {
        frame: None,
        ..computer_use::service().view()
    }
}

/// Capture and injection block (pauses, settling), so they run off the reactor.
async fn blocking<F>(work: F) -> Result<RpcReply, RpcError>
where
    F: FnOnce() -> Result<computer_use::Observation, ComputerUseError> + Send + 'static,
{
    let seen = tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| RpcError::Failed(format!("computer use task failed: {e}")))?
        .map_err(failed)?;
    Ok(RpcReply::Value(seen.to_json()))
}

/// App-mode calls, also blocking.
async fn blocking_app<F>(work: F) -> Result<RpcReply, RpcError>
where
    F: FnOnce() -> Result<computer_use::apps::AppObservation, ComputerUseError> + Send + 'static,
{
    let seen = tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| RpcError::Failed(format!("computer use task failed: {e}")))?
        .map_err(failed)?;
    Ok(RpcReply::Value(seen.to_json()))
}

/// A switch that waits for apps on the hidden desktop to close.
async fn switch<F>(work: F) -> Result<RpcReply, RpcError>
where
    F: FnOnce() -> Result<(), ComputerUseError> + Send + 'static,
{
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| RpcError::Failed(format!("computer use task failed: {e}")))?
        .map_err(failed)?;
    RpcReply::value(&status())
}

pub(super) async fn dispatch(
    method: &str,
    params: serde_json::Value,
) -> Result<RpcReply, RpcError> {
    let service = computer_use::service();
    match method {
        methods::COMPUTER_USE_STATUS => RpcReply::value(&status()),
        methods::SET_COMPUTER_USE_ENABLED => {
            let p: SetEnabledParams = parse_params(params)?;
            switch(move || service.set_enabled(p.enabled)).await
        }
        methods::SET_COMPUTER_USE_PERSONAL_DATA => {
            let p: SetEnabledParams = parse_params(params)?;
            service.set_personal_data(p.enabled).map_err(failed)?;
            RpcReply::value(&status())
        }
        methods::SET_COMPUTER_USE_CLIPBOARD_SECRETS => {
            let p: SetEnabledParams = parse_params(params)?;
            service.set_clipboard_secrets(p.enabled).map_err(failed)?;
            RpcReply::value(&status())
        }
        methods::SET_COMPUTER_USE_HIDDEN_DESKTOP => {
            let p: SetEnabledParams = parse_params(params)?;
            switch(move || service.set_hidden_desktop(p.enabled)).await
        }
        methods::WATCH_COMPUTER_USE => Ok(RpcReply::Stream(watch_stream(service.watch()))),
        methods::COMPUTER_USE_SCREENSHOT => {
            let p: LookParams = if params.is_null() {
                LookParams::default()
            } else {
                parse_params(params)?
            };
            let caller = p.caller.unwrap_or_default();
            blocking(move || service.screenshot(&caller)).await
        }
        methods::COMPUTER_USE_ACTION => {
            let p: ActParams = parse_params(params)?;
            let caller = p.caller.unwrap_or_default();
            blocking(move || service.act(&caller, p.action, p.frame)).await
        }
        methods::COMPUTER_USE_APPS => {
            let p: LookParams = if params.is_null() {
                LookParams::default()
            } else {
                parse_params(params)?
            };
            let caller = p.caller.unwrap_or_default();
            let text = tokio::task::spawn_blocking(move || service.list_apps(&caller))
                .await
                .map_err(|e| RpcError::Failed(format!("computer use task failed: {e}")))?
                .map_err(failed)?;
            Ok(RpcReply::Value(serde_json::json!({ "apps": text })))
        }
        methods::COMPUTER_USE_APP_STATE => {
            let p: AppParams = parse_params(params)?;
            let caller = p.caller.unwrap_or_default();
            blocking_app(move || service.app_state(&caller, &p.app)).await
        }
        methods::COMPUTER_USE_APP_ACTION => {
            let p: AppActParams = parse_params(params)?;
            let caller = p.caller.unwrap_or_default();
            blocking_app(move || service.app_act(&caller, &p.app, p.action)).await
        }
        methods::COMPUTER_USE_DESKTOP => {
            let p: DesktopParams = parse_params(params)?;
            let caller = p.caller.unwrap_or_default();
            blocking_app(move || service.desktop_tool(&caller, p.request)).await
        }
        other => Err(RpcError::UnknownMethod(other.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computer_use_is_never_device_addressable() {
        for method in [
            methods::COMPUTER_USE_STATUS,
            methods::SET_COMPUTER_USE_ENABLED,
            methods::SET_COMPUTER_USE_PERSONAL_DATA,
            methods::SET_COMPUTER_USE_CLIPBOARD_SECRETS,
            methods::WATCH_COMPUTER_USE,
            methods::COMPUTER_USE_SCREENSHOT,
            methods::COMPUTER_USE_ACTION,
            methods::COMPUTER_USE_APPS,
            methods::COMPUTER_USE_APP_STATE,
            methods::COMPUTER_USE_APP_ACTION,
        ] {
            assert!(handles(method));
            assert!(!forwardable(method), "{method} must stay local");
        }
    }
}
