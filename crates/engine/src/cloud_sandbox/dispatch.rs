//! The host's sandbox RPCs (docs/design/cloud-sandboxes.md, "For the
//! apps"): the agent's (`CloudSandboxRun`, …, over IPC), the apps' per
//! session (forwardable to the session's host), and the account's list and
//! controls (IPC, through the edge).

use halterio_rpc::{RpcError, RpcReply, methods, parse_params};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{CloudSandboxes, RunParams, sandbox_name};

pub(crate) fn handles(method: &str) -> bool {
    matches!(
        method,
        methods::CLOUD_SANDBOX_TOOLS
            | methods::CLOUD_SANDBOX_RUN
            | methods::CLOUD_SANDBOX_EXPOSE
            | methods::CLOUD_SANDBOX_RUNS
            | methods::CLOUD_SANDBOX_OUTPUT
            | methods::WATCH_CLOUD_SANDBOX_RUN
            | methods::CLOUD_SANDBOX_STOP_RUN
            | methods::CLOUD_SANDBOX_PATCH
            | methods::CLOUD_SANDBOX_RELEASE
            | methods::GET_CLOUD_SANDBOX_SETTINGS
            | methods::SET_CLOUD_SANDBOX_SETTINGS
            | methods::CLOUD_SANDBOXES
            | methods::CLOUD_SANDBOX_START
            | methods::CLOUD_SANDBOX_STOP
            | methods::CLOUD_SANDBOX_DELETE
            | methods::CLOUD_SANDBOX_SCREEN
    )
}

/// The ones a controller may send to the session's host
/// (`rpc.rs::forwardable`).
pub(crate) fn forwardable(method: &str) -> bool {
    matches!(
        method,
        methods::CLOUD_SANDBOX_RUNS
            | methods::CLOUD_SANDBOX_OUTPUT
            | methods::WATCH_CLOUD_SANDBOX_RUN
            | methods::CLOUD_SANDBOX_STOP_RUN
            | methods::CLOUD_SANDBOX_PATCH
            | methods::CLOUD_SANDBOX_RELEASE
            | methods::GET_CLOUD_SANDBOX_SETTINGS
            | methods::SET_CLOUD_SANDBOX_SETTINGS
    )
}

/// The streams among them.
pub(crate) fn is_stream(method: &str) -> bool {
    method == methods::WATCH_CLOUD_SANDBOX_RUN
}

/// `sandbox` on the calls that act on one of a session's sandboxes: its
/// name; absent, the session's first.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Chat {
    chat_id: String,
    #[serde(default)]
    sandbox: Option<String>,
}

/// A run's calls find the run in whichever of the session's sandboxes has
/// it; `sandbox` is taken and not needed.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Run {
    chat_id: String,
    run_id: String,
    #[serde(default)]
    #[allow(dead_code)]
    sandbox: Option<String>,
    #[serde(default)]
    offset: u64,
    #[serde(default)]
    limit: Option<usize>,
    /// The last `limit` bytes instead of from `offset`.
    #[serde(default)]
    from_end: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Port {
    chat_id: String,
    port: u16,
    #[serde(default)]
    sandbox: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Patch {
    chat_id: String,
    action: String,
    #[serde(default)]
    sandbox: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Release {
    chat_id: String,
    #[serde(default)]
    delete: bool,
    #[serde(default)]
    sandbox: Option<String>,
    /// Every sandbox of the session.
    #[serde(default)]
    all: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Id {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Screen {
    id: String,
    #[serde(default = "desktop")]
    view: String,
    #[serde(default)]
    theme: Option<String>,
}

fn desktop() -> String {
    "desktop".into()
}

fn failed(message: String) -> RpcError {
    RpcError::Failed(message)
}

/// A checked `sandbox` name.
fn named(sandbox: Option<&str>) -> Result<Option<String>, RpcError> {
    sandbox_name(sandbox).map_err(RpcError::BadParams)
}

/// Strip what the router added before a typed parse.
fn plain(mut params: Value) -> Value {
    if let Some(map) = params.as_object_mut() {
        map.remove("targetDeviceId");
    }
    params
}

pub(crate) async fn dispatch(
    sandboxes: &CloudSandboxes,
    method: &str,
    params: Value,
) -> Result<RpcReply, RpcError> {
    let params = plain(params);
    match method {
        methods::CLOUD_SANDBOX_TOOLS => {
            let p: Chat = parse_params(params)?;
            RpcReply::value(&match sandboxes.tools(&p.chat_id).await {
                Ok(()) => json!({ "available": true }),
                Err(reason) => json!({ "available": false, "reason": reason }),
            })
        }
        methods::CLOUD_SANDBOX_RUN => {
            let p: RunParams = parse_params(params)?;
            let result = Box::pin(sandboxes.run(p)).await.map_err(failed)?;
            RpcReply::value(&result)
        }
        methods::CLOUD_SANDBOX_EXPOSE => {
            let p: Port = parse_params(params)?;
            let name = named(p.sandbox.as_deref())?;
            RpcReply::value(
                &sandboxes
                    .expose(&p.chat_id, name.as_deref(), p.port)
                    .await
                    .map_err(failed)?,
            )
        }
        methods::CLOUD_SANDBOX_RUNS => {
            let p: Chat = parse_params(params)?;
            let name = named(p.sandbox.as_deref())?;
            RpcReply::value(&sandboxes.status(&p.chat_id, name.as_deref()).await)
        }
        methods::CLOUD_SANDBOX_OUTPUT => {
            let p: Run = parse_params(params)?;
            RpcReply::value(
                &sandboxes
                    .output(&p.chat_id, &p.run_id, p.offset, p.limit, p.from_end)
                    .await
                    .map_err(failed)?,
            )
        }
        methods::WATCH_CLOUD_SANDBOX_RUN => {
            let p: Run = parse_params(params)?;
            Ok(RpcReply::Stream(
                sandboxes
                    .watch_run(&p.chat_id, &p.run_id, p.offset)
                    .map_err(failed)?,
            ))
        }
        methods::CLOUD_SANDBOX_STOP_RUN => {
            let p: Run = parse_params(params)?;
            RpcReply::value(
                &sandboxes
                    .stop_run(&p.chat_id, &p.run_id)
                    .await
                    .map_err(failed)?,
            )
        }
        methods::CLOUD_SANDBOX_PATCH => {
            let p: Patch = parse_params(params)?;
            let apply = match p.action.as_str() {
                "apply" => true,
                "drop" => false,
                other => {
                    return Err(RpcError::BadParams(format!(
                        "action is \"apply\" or \"drop\", not {other:?}"
                    )));
                }
            };
            let name = named(p.sandbox.as_deref())?;
            RpcReply::value(
                &sandboxes
                    .patch(&p.chat_id, name.as_deref(), apply)
                    .await
                    .map_err(failed)?,
            )
        }
        methods::CLOUD_SANDBOX_RELEASE => {
            let p: Release = parse_params(params)?;
            let name = named(p.sandbox.as_deref())?;
            let record = if p.all {
                sandboxes.release_all(&p.chat_id, p.delete).await
            } else {
                sandboxes
                    .release(&p.chat_id, name.as_deref(), p.delete)
                    .await
            }
            .map_err(failed)?;
            RpcReply::value(&json!({ "sandbox": record }))
        }
        methods::GET_CLOUD_SANDBOX_SETTINGS => RpcReply::value(&sandboxes.settings()),
        methods::SET_CLOUD_SANDBOX_SETTINGS => {
            RpcReply::value(&sandboxes.set_settings(&params).map_err(failed)?)
        }
        methods::CLOUD_SANDBOXES => RpcReply::value(&sandboxes.list().await.map_err(failed)?),
        methods::CLOUD_SANDBOX_START | methods::CLOUD_SANDBOX_STOP => {
            let p: Id = parse_params(params)?;
            let start = method == methods::CLOUD_SANDBOX_START;
            RpcReply::value(
                &sandboxes
                    .account_action(&p.id, start)
                    .await
                    .map_err(failed)?,
            )
        }
        methods::CLOUD_SANDBOX_DELETE => {
            let p: Id = parse_params(params)?;
            sandboxes.account_delete(&p.id).await.map_err(failed)?;
            RpcReply::value(&json!({}))
        }
        methods::CLOUD_SANDBOX_SCREEN => {
            let p: Screen = parse_params(params)?;
            RpcReply::value(
                &sandboxes
                    .screen(&p.id, &p.view, p.theme.as_deref())
                    .await
                    .map_err(failed)?,
            )
        }
        _ => Err(RpcError::Failed(format!("unknown method {method}"))),
    }
}
