//! Worktree environment RPCs (IM17, `crate::worktree_env`): a project's
//! variables and its `.worktreeinclude`, on the device that owns the project.
//!
//! `GetProjectEnvironment` answers names only. A value comes back only from
//! `RevealProjectVariable`, to this device's own app alone: the Direct Link
//! policy keeps it local, the relay refuses it with `SetProjectVariables`
//! (`crate::secret_requests::refused_over_relay`), and the handler itself
//! refuses any other device (security review 2026-11-26, A-04).

use halterio_proto::worktree_env::{ProjectEnvironmentSnapshot, ProjectVariable};

use super::*;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpaceParams {
    space_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetParams {
    space_id: String,
    #[serde(default)]
    set: Vec<ProjectVariable>,
    #[serde(default)]
    remove: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RevealParams {
    space_id: String,
    name: String,
}

pub(super) fn handles(method: &str) -> bool {
    matches!(
        method,
        methods::GET_PROJECT_ENVIRONMENT
            | methods::SET_PROJECT_VARIABLES
            | methods::REVEAL_PROJECT_VARIABLE
            | methods::CREATE_WORKTREE_INCLUDE
    )
}

impl EngineRpc {
    pub(super) async fn project_env_call(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        let Some(env) = self.worktree_env.clone() else {
            return Err(RpcError::Failed(
                "Project variables aren’t available on this device".into(),
            ));
        };
        let failed = |err: crate::EngineError| RpcError::Failed(err.to_string());
        match method {
            methods::GET_PROJECT_ENVIRONMENT => {
                let p: SpaceParams = parse_params(params)?;
                let space = self.local_project_action_space(&p.space_id)?;
                RpcReply::value(&snapshot(&env, &space))
            }
            methods::SET_PROJECT_VARIABLES => {
                let p: SetParams = parse_params(params)?;
                let space = self.local_project_action_space(&p.space_id)?;
                let store = env.variables().clone();
                let root = std::path::PathBuf::from(&space.path);
                let space_id = space.id.clone();
                tokio::task::spawn_blocking(move || store.apply(&space_id, &root, p.set, p.remove))
                    .await
                    .map_err(|err| RpcError::Failed(err.to_string()))?
                    .map_err(failed)?;
                RpcReply::value(&snapshot(&env, &space))
            }
            methods::REVEAL_PROJECT_VARIABLE => {
                if !halterio_rpc::caller().is_local() {
                    return Err(RpcError::Failed(
                        "A variable’s value is shown only in Halterio on this computer".into(),
                    ));
                }
                let p: RevealParams = parse_params(params)?;
                let space = self.local_project_action_space(&p.space_id)?;
                let value = env
                    .variables()
                    .value(&space.id, &p.name)
                    .ok_or_else(|| RpcError::Failed("That variable isn’t set any more".into()))?;
                RpcReply::value(&serde_json::json!({ "value": value }))
            }
            methods::CREATE_WORKTREE_INCLUDE => {
                let p: SpaceParams = parse_params(params)?;
                let space = self.local_project_action_space(&p.space_id)?;
                crate::worktree_env::include::create_default(std::path::Path::new(&space.path))
                    .map_err(RpcError::Failed)?;
                RpcReply::value(&snapshot(&env, &space))
            }
            _ => Err(RpcError::Failed(format!("unknown method: {method}"))),
        }
    }
}

fn snapshot(env: &crate::worktree_env::WorktreeEnv, space: &Space) -> ProjectEnvironmentSnapshot {
    ProjectEnvironmentSnapshot {
        space_id: space.id.clone(),
        variables: env.variables().names(&space.id),
        worktree_include: crate::worktree_env::include::exists(std::path::Path::new(&space.path)),
    }
}
