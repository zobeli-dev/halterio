//! Simulators RPCs (`crate::simulators`). Local only: not in `forwardable`, and the
//! device-room relay refuses them (`simulators::refuse_over_relay`).

use super::*;
use crate::simulators::{self, SettingsPatch, SimulatorPlatform, SimulatorsError};
use base64::Engine as _;

pub(super) use crate::simulators::is_method as handles;

#[derive(Deserialize, Default)]
struct AgentParams {
    #[serde(default)]
    agent: bool,
}

#[derive(Deserialize)]
struct DeviceParams {
    platform: SimulatorPlatform,
    id: String,
    #[serde(default)]
    agent: bool,
    #[serde(default)]
    caller: Option<String>,
}

fn failed(error: SimulatorsError) -> RpcError {
    RpcError::Failed(error.to_string())
}

fn params_or_default<T: serde::de::DeserializeOwned + Default>(
    params: serde_json::Value,
) -> Result<T, RpcError> {
    if params.is_null() {
        Ok(T::default())
    } else {
        parse_params(params)
    }
}

pub(super) async fn dispatch(
    method: &str,
    params: serde_json::Value,
) -> Result<RpcReply, RpcError> {
    let Some(service) = simulators::service() else {
        return Err(RpcError::Failed("simulators are not available".into()));
    };
    match method {
        methods::SIMULATORS_STATUS => {
            service.check_platforms().await;
            RpcReply::value(&service.view())
        }
        methods::WATCH_SIMULATORS => Ok(RpcReply::Stream(watch_stream(service.watch()))),
        methods::CONFIGURE_SIMULATORS => {
            let patch: SettingsPatch = parse_params(params)?;
            service.configure(patch).await.map_err(failed)?;
            RpcReply::value(&service.view())
        }
        methods::REFRESH_SIMULATORS => {
            let p: AgentParams = params_or_default(params)?;
            if p.agent {
                service.check_agent_access().map_err(failed)?;
            }
            let devices = service.refresh().await.map_err(failed)?;
            Ok(RpcReply::Value(
                serde_json::json!({ "simulators": devices }),
            ))
        }
        methods::OPEN_SIMULATOR => {
            let p: DeviceParams = parse_params(params)?;
            if p.agent {
                service.check_agent_access().map_err(failed)?;
            }
            let agent = p.agent.then_some(p.caller);
            let device = service
                .open(p.platform, &p.id, agent)
                .await
                .map_err(failed)?;
            RpcReply::value(&device)
        }
        methods::SHUTDOWN_SIMULATOR => {
            let p: DeviceParams = parse_params(params)?;
            if p.agent {
                service.check_agent_access().map_err(failed)?;
            }
            service.shutdown(p.platform, &p.id).await.map_err(failed)?;
            Ok(RpcReply::Value(serde_json::json!({})))
        }
        methods::SIMULATOR_SCREENSHOT => {
            let p: DeviceParams = parse_params(params)?;
            if p.agent {
                service.check_agent_access().map_err(failed)?;
            }
            let png = service
                .screenshot(p.platform, &p.id)
                .await
                .map_err(failed)?;
            Ok(RpcReply::Value(serde_json::json!({
                "image": {
                    "data": base64::engine::general_purpose::STANDARD.encode(png),
                    "mimeType": "image/png",
                },
            })))
        }
        other => Err(RpcError::UnknownMethod(other.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simulators_are_never_device_addressable() {
        for method in [
            methods::SIMULATORS_STATUS,
            methods::WATCH_SIMULATORS,
            methods::CONFIGURE_SIMULATORS,
            methods::REFRESH_SIMULATORS,
            methods::OPEN_SIMULATOR,
            methods::SHUTDOWN_SIMULATOR,
            methods::SIMULATOR_SCREENSHOT,
        ] {
            assert!(handles(method));
            assert!(!forwardable(method), "{method} must stay local");
        }
    }
}
