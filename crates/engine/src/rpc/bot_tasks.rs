//! Halterio bot task RPCs (`crate::bot_tasks`, docs/design/halterio-bot.md
//! §11.3). Delivering a task is local only: the CLI on this computer calls
//! it, never a paired device or the relay. The settings are the computer's,
//! reachable with `targetDeviceId` like its other settings.

use super::*;
use halterio_proto::bot_tasks::{BotTask, BotTaskSettings};

/// What a caller that isn't on this computer gets for `DeliverBotTask`.
pub(crate) const DELIVER_REFUSAL: &str =
    "A task is handed over on the computer that runs it, not from another device.";

pub(super) fn handles(method: &str) -> bool {
    matches!(
        method,
        methods::DELIVER_BOT_TASK | methods::GET_BOT_TASK_SETTINGS | methods::SET_BOT_TASK_SETTINGS
    )
}

pub(super) async fn dispatch(
    tasks: &crate::bot_tasks::BotTasks,
    method: &str,
    params: serde_json::Value,
) -> Result<RpcReply, RpcError> {
    match method {
        methods::DELIVER_BOT_TASK => {
            if !halterio_rpc::caller().is_local() {
                return Err(RpcError::Failed(DELIVER_REFUSAL.into()));
            }
            #[derive(Deserialize)]
            struct P {
                task: serde_json::Value,
            }
            let p: P = parse_params(params)?;
            // A task this engine can't read is refused, not an RPC error:
            // the CLI prints one verdict line either way.
            let verdict = match serde_json::from_value::<BotTask>(p.task) {
                Ok(task) => tasks.deliver(task).await,
                Err(_) => {
                    halterio_proto::bot_tasks::DeliverVerdict::refused("the task isn’t valid")
                }
            };
            RpcReply::value(&verdict)
        }
        methods::GET_BOT_TASK_SETTINGS => RpcReply::value(&tasks.settings()),
        methods::SET_BOT_TASK_SETTINGS => {
            #[derive(Deserialize)]
            struct P {
                settings: BotTaskSettings,
            }
            let p: P = parse_params(params)?;
            RpcReply::value(
                &tasks
                    .set_settings(p.settings)
                    .map_err(|e| RpcError::Failed(e.to_string()))?,
            )
        }
        _ => Err(RpcError::UnknownMethod(method.into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_reach_the_computer_but_delivery_stays_local() {
        assert!(handles(methods::DELIVER_BOT_TASK));
        assert!(forwardable(methods::GET_BOT_TASK_SETTINGS));
        assert!(forwardable(methods::SET_BOT_TASK_SETTINGS));
        assert!(!forwardable(methods::DELIVER_BOT_TASK));
    }
}
