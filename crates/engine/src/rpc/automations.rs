//! Automations RPCs (`crate::automations`). Device-addressable: a paired
//! device or another of the person's devices reaches them with
//! `targetDeviceId`, under the remote scopes in `halterio-remote`'s policy.

use super::*;
use halterio_proto::automations::{Automation, Outcome, RunStatus};

pub(super) fn handles(method: &str) -> bool {
    matches!(
        method,
        methods::WATCH_AUTOMATIONS
            | methods::LIST_AUTOMATIONS
            | methods::SAVE_AUTOMATION
            | methods::DELETE_AUTOMATION
            | methods::SET_AUTOMATION_ENABLED
            | methods::RUN_AUTOMATION
            | methods::LIST_AUTOMATION_RUNS
            | methods::UPDATE_AUTOMATION_RUN
            | methods::CANCEL_AUTOMATION_RUN
            | methods::GET_AUTOMATION_MEMORY
            | methods::SET_AUTOMATION_MEMORY
            | methods::PROPOSE_AUTOMATION_CHANGE
            | methods::START_WATCHER
            | methods::RESOLVE_AUTOMATION_CHANGE
            | methods::TEST_AUTOMATION_PREFLIGHT
            | methods::LIST_AUTOMATION_PROMPT_FILES
            | methods::CONFIGURE_AUTOMATIONS
            | methods::REPORT_AUTOMATION_RESULT
            | methods::RESCHEDULE_AUTOMATION
            | methods::GET_AUTOMATION_RUN_TOOLS
            | methods::CONNECT_AUTOMATION_INTEGRATION
            | methods::DISCONNECT_AUTOMATION_INTEGRATION
            | methods::LIST_LINEAR_TEAMS
            | methods::START_AUTOMATION_INTEGRATION_LOGIN
            | methods::POLL_AUTOMATION_INTEGRATION_LOGIN
            | methods::DELIVER_AUTOMATION_WEBHOOK
            | methods::SET_AUTOMATION_WEBHOOK_KEY
    )
}

fn failed(error: crate::EngineError) -> RpcError {
    RpcError::Failed(error.to_string())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IdParams {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveParams {
    automation: Automation,
    #[serde(default)]
    confirm_full_access: bool,
    /// Sent by a client that shows webhooks (H15); without it the stored
    /// webhook stays (`keep_webhook_from_older_client`).
    #[serde(default)]
    knows_webhooks: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WatchParams {
    chat_id: String,
    on: String,
    #[serde(default)]
    link: Option<String>,
    triggers: Vec<halterio_proto::automations::Trigger>,
    #[serde(default)]
    note: Option<String>,
    #[serde(default)]
    expires_in_hours: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EnabledParams {
    id: String,
    enabled: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RunParams {
    id: String,
    #[serde(default)]
    text: Option<String>,
    /// Who asked, for the run's label ("Run now", "CLI", "an agent").
    #[serde(default)]
    source: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RunsParams {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    status: Option<RunStatus>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateRunParams {
    #[serde(default)]
    run_id: Option<String>,
    #[serde(default)]
    read: Option<bool>,
    #[serde(default)]
    archived: Option<bool>,
    #[serde(default)]
    all_read: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RunIdParams {
    run_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MemoryParams {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    chat_id: Option<String>,
    content: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProposeParams {
    #[serde(default)]
    automation_id: Option<String>,
    /// A whole definition (create, or replace).
    #[serde(default)]
    automation: Option<serde_json::Value>,
    /// A JSON merge patch over the current definition (update).
    #[serde(default)]
    patch: Option<serde_json::Value>,
    #[serde(default)]
    chat_id: Option<String>,
    #[serde(default)]
    note: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResolveParams {
    change_id: String,
    approve: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreflightParams {
    automation: Automation,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectParams {
    project_id: String,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct ConfigureParams {
    #[serde(default)]
    max_concurrent_runs: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReportParams {
    chat_id: String,
    status: Outcome,
    #[serde(default)]
    summary: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RescheduleParams {
    chat_id: String,
    at: chrono::DateTime<chrono::Utc>,
}

/// RFC 7396: objects merge, anything else replaces, `null` deletes.
fn merge_patch(target: &mut serde_json::Value, patch: &serde_json::Value) {
    match patch {
        serde_json::Value::Object(patch) => {
            if !target.is_object() {
                *target = serde_json::json!({});
            }
            let map = target.as_object_mut().expect("object");
            for (k, v) in patch {
                if v.is_null() {
                    map.remove(k);
                } else {
                    merge_patch(map.entry(k.clone()).or_insert(serde_json::Value::Null), v);
                }
            }
        }
        other => *target = other.clone(),
    }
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

/// An agent's proposal may carry tool settings as secretRefs from its own
/// `request_secret` cards; each must be live and saved for that chat.
fn check_secret_refs(
    proposed: &Automation,
    chat_id: Option<&str>,
    secrets: Option<&crate::secret_requests::SecretRequests>,
) -> Result<(), RpcError> {
    for tool in &proposed.tools {
        for (key, value) in &tool.env {
            if !halterio_proto::secret_requests::is_secret_ref(value) {
                continue;
            }
            let live = secrets
                .zip(chat_id)
                .is_some_and(|(secrets, chat)| secrets.has_ref(value, chat));
            if !live {
                return Err(RpcError::Failed(format!(
                    "The secretRef for {key} ({}) was already used, expired, or came from another \
                     chat. Ask again with request_secret.",
                    tool.name
                )));
            }
        }
    }
    Ok(())
}

/// The calls an automation run's agent makes on its own engine (and this
/// computer's app may): never another device's, over the relay or Direct
/// Link (security review 2026-11-26, A-08; the Direct Link policy keeps them
/// local too).
fn agent_only(method: &str) -> bool {
    matches!(
        method,
        methods::PROPOSE_AUTOMATION_CHANGE
            | methods::REPORT_AUTOMATION_RESULT
            | methods::RESCHEDULE_AUTOMATION
            // A watcher needs no approval and sends its chat a message this
            // host seals (security audit 2026-12-05, RC-3).
            | methods::START_WATCHER
    )
}

pub(crate) const AGENT_ONLY_REFUSAL: &str =
    "Only the automation’s own run can do that, on the computer it runs on";

fn refused_for(method: &str, caller: &halterio_rpc::Caller) -> bool {
    agent_only(method) && caller.is_remote()
}

pub(super) async fn dispatch(
    automations: &crate::Automations,
    secrets: Option<&crate::secret_requests::SecretRequests>,
    method: &str,
    params: serde_json::Value,
) -> Result<RpcReply, RpcError> {
    if refused_for(method, &halterio_rpc::caller()) {
        return Err(RpcError::Failed(AGENT_ONLY_REFUSAL.into()));
    }
    match method {
        methods::WATCH_AUTOMATIONS => Ok(RpcReply::Stream(watch_stream(automations.watch()))),
        methods::LIST_AUTOMATIONS => RpcReply::value(&automations.snapshot()),
        methods::SAVE_AUTOMATION => {
            let mut p: SaveParams = parse_params(params)?;
            if !p.knows_webhooks {
                automations.keep_webhook_from_older_client(&mut p.automation);
            }
            RpcReply::value(
                &automations
                    .save(p.automation, p.confirm_full_access)
                    .map_err(failed)?,
            )
        }
        methods::DELETE_AUTOMATION => {
            let p: IdParams = parse_params(params)?;
            automations.delete(&p.id).map_err(failed)?;
            RpcReply::value(&serde_json::json!({}))
        }
        methods::SET_AUTOMATION_ENABLED => {
            let p: EnabledParams = parse_params(params)?;
            RpcReply::value(&automations.set_enabled(&p.id, p.enabled).map_err(failed)?)
        }
        methods::RUN_AUTOMATION => {
            let p: RunParams = parse_params(params)?;
            let source = p.source.unwrap_or_else(|| "Run now".into());
            let runs = automations
                .run_now(&p.id, p.text, &source)
                .await
                .map_err(failed)?;
            RpcReply::value(&serde_json::json!({ "runs": runs }))
        }
        methods::LIST_AUTOMATION_RUNS => {
            let p: RunsParams = params_or_default(params)?;
            let runs = automations
                .runs(p.id.as_deref(), p.status, p.limit.unwrap_or(100))
                .map_err(failed)?;
            RpcReply::value(&serde_json::json!({ "runs": runs }))
        }
        methods::UPDATE_AUTOMATION_RUN => {
            let p: UpdateRunParams = parse_params(params)?;
            if p.all_read {
                automations.mark_all_read().map_err(failed)?;
                return RpcReply::value(&serde_json::json!({}));
            }
            let run_id = p
                .run_id
                .ok_or_else(|| RpcError::Failed("runId is required".into()))?;
            RpcReply::value(
                &automations
                    .update_run(&run_id, p.read, p.archived)
                    .map_err(failed)?,
            )
        }
        methods::CANCEL_AUTOMATION_RUN => {
            let p: RunIdParams = parse_params(params)?;
            RpcReply::value(&automations.cancel_run(&p.run_id).await.map_err(failed)?)
        }
        methods::GET_AUTOMATION_MEMORY => {
            let p: IdParams = parse_params(params)?;
            let content = automations.memory(&p.id).map_err(failed)?;
            RpcReply::value(&serde_json::json!({ "content": content }))
        }
        methods::SET_AUTOMATION_MEMORY => {
            let p: MemoryParams = parse_params(params)?;
            let id = match (p.id, p.chat_id) {
                (Some(id), _) => id,
                (None, Some(chat)) => automations
                    .automation_for_chat(&chat)
                    .ok_or_else(|| RpcError::Failed("This chat is not an automation run".into()))?,
                (None, None) => return Err(RpcError::Failed("id is required".into())),
            };
            automations.set_memory(&id, &p.content).map_err(failed)?;
            RpcReply::value(&serde_json::json!({}))
        }
        methods::PROPOSE_AUTOMATION_CHANGE => {
            let p: ProposeParams = parse_params(params)?;
            let snapshot = automations.snapshot();
            let mut value = match (&p.automation_id, p.automation) {
                (_, Some(whole)) => whole,
                (Some(id), None) => snapshot
                    .automation(id)
                    .map(|view| serde_json::to_value(&view.automation))
                    .transpose()
                    .map_err(|e| RpcError::Failed(e.to_string()))?
                    .ok_or_else(|| RpcError::Failed("Automation not found".into()))?,
                (None, None) => {
                    return Err(RpcError::Failed(
                        "automation or automationId is required".into(),
                    ));
                }
            };
            if let Some(patch) = &p.patch {
                merge_patch(&mut value, patch);
            }
            let proposed: Automation = serde_json::from_value(value)
                .map_err(|e| RpcError::Failed(format!("invalid automation: {e}")))?;
            check_secret_refs(&proposed, p.chat_id.as_deref(), secrets)?;
            let change = automations
                .propose(p.automation_id.as_deref(), proposed, p.chat_id, p.note)
                .map_err(failed)?;
            RpcReply::value(&change)
        }
        methods::START_WATCHER => {
            let p: WatchParams = parse_params(params)?;
            let automation = automations
                .start_watcher(crate::automations::WatchSpec {
                    chat_id: p.chat_id,
                    on: p.on,
                    link: p.link,
                    triggers: p.triggers,
                    note: p.note,
                    expires_in_hours: p.expires_in_hours,
                })
                .map_err(failed)?;
            RpcReply::value(&serde_json::json!({ "automation": automation }))
        }
        methods::RESOLVE_AUTOMATION_CHANGE => {
            let p: ResolveParams = parse_params(params)?;
            let chat = automations
                .snapshot()
                .pending
                .into_iter()
                .find(|c| c.id == p.change_id)
                .and_then(|c| c.requested_by_chat);
            let mut take = |secret_ref: &str| {
                let value = secrets?.consume_ref(secret_ref, chat.as_deref()?).ok()?;
                Some(value.as_str().to_owned())
            };
            let resolved = automations
                .resolve_with(&p.change_id, p.approve, &mut take)
                .map_err(failed)?;
            RpcReply::value(&serde_json::json!({
                "automation": resolved.automation,
                "missingSecrets": resolved.missing_secrets,
            }))
        }
        methods::TEST_AUTOMATION_PREFLIGHT => {
            let p: PreflightParams = parse_params(params)?;
            RpcReply::value(&automations.test_preflight(&p.automation).await)
        }
        methods::LIST_AUTOMATION_PROMPT_FILES => {
            let p: ProjectParams = parse_params(params)?;
            let files = automations.prompt_files(&p.project_id).map_err(failed)?;
            RpcReply::value(&serde_json::json!({ "files": files }))
        }
        methods::CONFIGURE_AUTOMATIONS => {
            let p: ConfigureParams = params_or_default(params)?;
            automations
                .configure(p.max_concurrent_runs)
                .map_err(failed)?;
            RpcReply::value(&automations.snapshot())
        }
        methods::REPORT_AUTOMATION_RESULT => {
            let p: ReportParams = parse_params(params)?;
            RpcReply::value(
                &automations
                    .report_result(&p.chat_id, p.status, &p.summary)
                    .await
                    .map_err(failed)?,
            )
        }
        methods::CONNECT_AUTOMATION_INTEGRATION => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                name: String,
                api_key: String,
            }
            let p: P = parse_params(params)?;
            let user = automations
                .connect_integration(&p.name, &p.api_key)
                .await
                .map_err(failed)?;
            RpcReply::value(&serde_json::json!({ "user": user }))
        }
        methods::DISCONNECT_AUTOMATION_INTEGRATION => {
            #[derive(Deserialize)]
            struct P {
                name: String,
            }
            let p: P = parse_params(params)?;
            automations.disconnect_integration(&p.name).map_err(failed)?;
            RpcReply::value(&serde_json::json!({}))
        }
        methods::START_AUTOMATION_INTEGRATION_LOGIN => {
            #[derive(Deserialize)]
            struct P {
                name: String,
            }
            let p: P = parse_params(params)?;
            let url = automations
                .start_integration_login(&p.name)
                .await
                .map_err(failed)?;
            RpcReply::value(&serde_json::json!({ "url": url }))
        }
        methods::POLL_AUTOMATION_INTEGRATION_LOGIN => {
            #[derive(Deserialize)]
            struct P {
                #[serde(default)]
                cancel: bool,
            }
            let p: P = parse_params(params)?;
            RpcReply::value(&automations.poll_integration_login(p.cancel))
        }
        methods::LIST_LINEAR_TEAMS => {
            RpcReply::value(&automations.linear_catalog().await.map_err(failed)?)
        }
        methods::GET_AUTOMATION_RUN_TOOLS => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                chat_id: String,
            }
            let p: P = parse_params(params)?;
            let servers = automations.run_tools(&p.chat_id).map_err(failed)?;
            RpcReply::value(&serde_json::json!({ "servers": servers }))
        }
        methods::RESCHEDULE_AUTOMATION => {
            let p: RescheduleParams = parse_params(params)?;
            RpcReply::value(&automations.reschedule(&p.chat_id, p.at).map_err(failed)?)
        }
        // H15: an outside call, handed over on this computer.
        methods::DELIVER_AUTOMATION_WEBHOOK => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                #[serde(default)]
                automation: Option<String>,
                #[serde(default)]
                hook_id: Option<String>,
                /// Base64 (standard alphabet).
                #[serde(default)]
                body: String,
                #[serde(default)]
                headers: Vec<(String, String)>,
            }
            let p: P = parse_params(params)?;
            let key = p
                .hook_id
                .or(p.automation)
                .filter(|k| !k.trim().is_empty())
                .ok_or_else(|| RpcError::Failed("hookId or automation is required".into()))?;
            use base64::Engine as _;
            let body = base64::engine::general_purpose::STANDARD
                .decode(p.body.trim())
                .map_err(|_| RpcError::Failed("The body isn’t base64".into()))?;
            RpcReply::value(
                &automations
                    .deliver_webhook(&key, body, p.headers)
                    .await
                    .map_err(failed)?,
            )
        }
        // H15: a webhook's signing key, made by the caller; never answered.
        methods::SET_AUTOMATION_WEBHOOK_KEY => {
            #[derive(Deserialize)]
            struct P {
                id: String,
                action: String,
                #[serde(default)]
                key: Option<String>,
            }
            let p: P = parse_params(params)?;
            let key = match p.action.as_str() {
                "set" => Some(
                    p.key
                        .filter(|k| !k.is_empty())
                        .ok_or_else(|| RpcError::Failed("key is required".into()))?,
                ),
                "remove" => None,
                other => {
                    return Err(RpcError::Failed(format!(
                        "action is \"set\" or \"remove\", not {other:?}"
                    )));
                }
            };
            RpcReply::value(
                &automations
                    .set_webhook_key(&p.id, key.as_deref())
                    .map_err(failed)?,
            )
        }
        other => Err(RpcError::UnknownMethod(other.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automations_are_device_addressable() {
        for method in [
            methods::WATCH_AUTOMATIONS,
            methods::LIST_AUTOMATIONS,
            methods::RUN_AUTOMATION,
            methods::SAVE_AUTOMATION,
            methods::RESOLVE_AUTOMATION_CHANGE,
        ] {
            assert!(handles(method));
            assert!(forwardable(method), "{method}");
        }
        assert!(is_stream_method(methods::WATCH_AUTOMATIONS));
        // H15: a webhook's key goes to its computer (Direct Link only).
        assert!(handles(methods::SET_AUTOMATION_WEBHOOK_KEY));
        assert!(forwardable(methods::SET_AUTOMATION_WEBHOOK_KEY));
        // Agent-only calls stay on the agent's own engine, and an outside
        // call is handed over on its own computer.
        for method in [
            methods::DELIVER_AUTOMATION_WEBHOOK,
            methods::REPORT_AUTOMATION_RESULT,
            methods::RESCHEDULE_AUTOMATION,
            methods::PROPOSE_AUTOMATION_CHANGE,
            methods::START_WATCHER,
            methods::GET_AUTOMATION_RUN_TOOLS,
        ] {
            assert!(!forwardable(method), "{method}");
        }
    }

    #[test]
    fn agent_only_calls_never_come_from_another_device() {
        use halterio_rpc::Caller;
        let direct = Caller::DirectLink {
            device_id: "phone".into(),
        };
        for method in [
            methods::PROPOSE_AUTOMATION_CHANGE,
            methods::REPORT_AUTOMATION_RESULT,
            methods::RESCHEDULE_AUTOMATION,
            methods::START_WATCHER,
        ] {
            assert!(refused_for(method, &Caller::Peer), "{method}");
            assert!(refused_for(method, &direct), "{method}");
            assert!(!refused_for(method, &Caller::Agent), "{method}");
            assert!(!refused_for(method, &Caller::Local), "{method}");
        }
        assert!(!refused_for(methods::RUN_AUTOMATION, &Caller::Peer));
    }

    #[test]
    fn merge_patches() {
        let mut target =
            serde_json::json!({ "name": "a", "policy": { "maxConcurrent": 1, "queueDepth": 5 } });
        merge_patch(
            &mut target,
            &serde_json::json!({ "policy": { "queueDepth": 2 }, "memory": true, "name": null }),
        );
        assert_eq!(
            target,
            serde_json::json!({ "policy": { "maxConcurrent": 1, "queueDepth": 2 }, "memory": true })
        );
    }
}
