//! Copy a project to another computer (T14, `crate::project_copy`).
//!
//! `CopyProject` is run by the person's own app on this engine: the plan
//! from the project's computer, a clone on the target, then each ignored
//! file read there and written here. Every step goes through [`handle`]
//! with `targetDeviceId`, so routing and its checks apply: the files'
//! contents (`ReadProjectCopyFile`, `WriteProjectCopyFile`) never cross the
//! account relay (`crate::secret_requests::refused_over_relay`), and
//! `CopyProject` refuses up front when files are asked for and either
//! computer isn't reached over Direct Link.
//!
//! [`handle`]: halterio_rpc::RpcService::handle

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use halterio_proto::Repo;
use halterio_proto::project_copy::{DIRECT_LINK_ONLY, ProjectCopyPlan, ProjectCopyResult};
use halterio_proto::worktree_env::{IncludeSkip, IncludeSkipReason};

use super::*;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlanParams {
    space_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReadParams {
    space_id: String,
    file: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CloneParams {
    url: String,
    parent: String,
    #[serde(default)]
    branch: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WriteParams {
    repo_path: String,
    file: String,
    content_base64: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CopyParams {
    space_id: String,
    /// The project's computer; this one when absent.
    #[serde(default)]
    source_device_id: Option<String>,
    target_device_id: String,
    parent: String,
    /// The ignored files to bring, from the plan the person saw. Empty: none.
    #[serde(default)]
    files: Vec<String>,
}

/// Whether the engine that answered doesn't know the method.
pub(super) fn unknown_method(err: &RpcError) -> bool {
    let text = err.to_string();
    matches!(err, RpcError::UnknownMethod(_))
        || text.contains("unknown method")
        // An older host's policy rules an unknown method local-only.
        || text.contains("is not available to paired devices")
}

/// A computer whose engine predates T14 answers the copy's calls with
/// "unknown method" (or its policy refuses a method it doesn't know): say
/// what to do instead of passing that on. Nothing was cloned by then, the
/// plan and the clone being the first call on each computer.
fn older_engine(device: &str, err: RpcError) -> RpcError {
    let text = err.to_string();
    if unknown_method(&err) && text.contains("ProjectCopy") {
        tracing::info!(device, error = %text, "project copy: the other engine is older");
        RpcError::Failed(
            "That computer’s Halterio is too old to copy projects. Update it, then try again."
                .into(),
        )
    } else {
        err
    }
}

pub(super) fn handles(method: &str) -> bool {
    matches!(
        method,
        methods::GET_PROJECT_COPY_PLAN
            | methods::READ_PROJECT_COPY_FILE
            | methods::CLONE_PROJECT_COPY
            | methods::WRITE_PROJECT_COPY_FILE
            | methods::COPY_PROJECT
    )
}

impl EngineRpc {
    pub(super) async fn project_copy_call(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        match method {
            methods::GET_PROJECT_COPY_PLAN => {
                let p: PlanParams = parse_params(params)?;
                let space = self.local_project_action_space(&p.space_id)?;
                let plan =
                    crate::project_copy::plan(&self.repos, std::path::Path::new(&space.path)).await;
                RpcReply::value(&plan)
            }
            methods::READ_PROJECT_COPY_FILE => {
                let p: ReadParams = parse_params(params)?;
                let space = self.local_project_action_space(&p.space_id)?;
                let bytes =
                    crate::project_copy::read_file(std::path::Path::new(&space.path), &p.file)
                        .await
                        .map_err(RpcError::Failed)?;
                RpcReply::value(&serde_json::json!({ "contentBase64": BASE64.encode(bytes) }))
            }
            methods::CLONE_PROJECT_COPY => {
                let p: CloneParams = parse_params(params)?;
                let repo =
                    crate::project_copy::clone(&self.repos, &p.url, &p.parent, p.branch.as_deref())
                        .await
                        .map_err(|err| RpcError::Failed(err.to_string()))?;
                RpcReply::value(&repo)
            }
            methods::WRITE_PROJECT_COPY_FILE => {
                let p: WriteParams = parse_params(params)?;
                let bytes = BASE64
                    .decode(p.content_base64.as_bytes())
                    .map_err(|err| RpcError::BadParams(format!("contentBase64: {err}")))?;
                crate::project_copy::write_file(
                    &self.repos,
                    std::path::Path::new(&p.repo_path),
                    &p.file,
                    bytes,
                )
                .await
                .map_err(RpcError::Failed)?;
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::COPY_PROJECT => {
                let p: CopyParams = parse_params(params)?;
                RpcReply::value(&self.copy_project(p).await?)
            }
            _ => Err(RpcError::Failed(format!("unknown method: {method}"))),
        }
    }

    /// Whether `device` is this one or a paired host with a live Direct Link.
    fn reached_end_to_end(&self, device: &str) -> bool {
        device == self.doc_host.device_id()
            || self
                .peers
                .as_ref()
                .is_some_and(|peers| peers.is_host(device) && peers.client(device).is_some())
    }

    /// A Cloud computer has an ordinary device id; the edge's list (kept by
    /// the peers) says which ones are (review of T14).
    pub(super) fn is_cloud_computer(&self, device: &str) -> bool {
        device.starts_with(halterio_proto::CLOUD_DEVICE_PREFIX)
            || self
                .peers
                .as_ref()
                .is_some_and(|peers| peers.lists_cloud_computer(device))
    }

    /// `method` on `device` (this one included), through the normal routing.
    pub(super) async fn call_on<T: serde::de::DeserializeOwned>(
        &self,
        device: &str,
        method: &str,
        mut params: serde_json::Value,
    ) -> Result<T, RpcError> {
        if let Some(map) = params.as_object_mut() {
            map.insert("targetDeviceId".into(), serde_json::json!(device));
        }
        let reply = <Self as RpcService>::handle(self, method, params)
            .await
            .map_err(|err| older_engine(device, err))?;
        match reply {
            RpcReply::Value(value) => serde_json::from_value(value)
                .map_err(|err| RpcError::Failed(format!("{method}: {err}"))),
            RpcReply::Stream(_) => Err(RpcError::Failed(format!("{method} answered a stream"))),
        }
    }

    async fn copy_project(&self, p: CopyParams) -> Result<ProjectCopyResult, RpcError> {
        let local = self.doc_host.device_id().to_string();
        let source = p.source_device_id.clone().unwrap_or_else(|| local.clone());
        let target = p.target_device_id.clone();
        if target == source {
            return Err(RpcError::BadParams(
                "Pick another computer to copy the project to".into(),
            ));
        }
        if self.is_cloud_computer(&target) || self.is_cloud_computer(&source) {
            return Err(RpcError::Failed(
                "Projects can’t be copied to a Cloud computer yet".into(),
            ));
        }
        // Before anything is cloned: a copy that can't bring the files asked
        // for doesn't start.
        if !p.files.is_empty()
            && !(self.reached_end_to_end(&source) && self.reached_end_to_end(&target))
        {
            return Err(RpcError::Failed(DIRECT_LINK_ONLY.into()));
        }
        let plan: ProjectCopyPlan = self
            .call_on(
                &source,
                methods::GET_PROJECT_COPY_PLAN,
                serde_json::json!({ "spaceId": p.space_id }),
            )
            .await?;
        if let Some(why) = plan.blocker() {
            return Err(RpcError::Failed(why));
        }
        let repo: Repo = self
            .call_on(
                &target,
                methods::CLONE_PROJECT_COPY,
                serde_json::json!({
                    "url": plan.origin_url,
                    "parent": p.parent,
                    "branch": plan.branch,
                }),
            )
            .await?;
        let mut copied = Vec::new();
        let mut skipped = Vec::new();
        for file in p.files {
            let offered = plan.files.iter().find(|offered| offered.path == file);
            if let Some(reason) = match offered {
                None => Some(IncludeSkipReason::Outside),
                Some(offered) => offered.skip,
            } {
                skipped.push(IncludeSkip { path: file, reason });
                continue;
            }
            match self.copy_one(&source, &target, &p.space_id, &repo.path, &file).await {
                Ok(()) => copied.push(file),
                Err(error) => {
                    tracing::warn!(file, %error, "project copy: an ignored file didn’t copy");
                    skipped.push(IncludeSkip {
                        path: file,
                        reason: IncludeSkipReason::Failed,
                    });
                }
            }
        }
        Ok(ProjectCopyResult {
            repo,
            copied,
            skipped,
        })
    }

    async fn copy_one(
        &self,
        source: &str,
        target: &str,
        space_id: &str,
        repo_path: &str,
        file: &str,
    ) -> Result<(), RpcError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Content {
            content_base64: String,
        }
        let content: Content = self
            .call_on(
                source,
                methods::READ_PROJECT_COPY_FILE,
                serde_json::json!({ "spaceId": space_id, "file": file }),
            )
            .await?;
        let _: serde_json::Value = self
            .call_on(
                target,
                methods::WRITE_PROJECT_COPY_FILE,
                serde_json::json!({
                    "repoPath": repo_path,
                    "file": file,
                    "contentBase64": content.content_base64,
                }),
            )
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_engine_is_named_instead_of_its_raw_error() {
        for err in [
            RpcError::UnknownMethod("GetProjectCopyPlan".into()),
            RpcError::Failed("unknown method: CloneProjectCopy".into()),
            RpcError::Failed("CloneProjectCopy is not available to paired devices".into()),
        ] {
            let said = older_engine("b", err).to_string();
            assert!(said.contains("too old to copy projects"), "{said}");
        }
        // Anything else passes through as it is.
        let other = older_engine("b", RpcError::Failed("Push main first".into()));
        assert_eq!(other.to_string(), "Push main first");
        let unrelated = older_engine("b", RpcError::UnknownMethod("ListRepos".into()));
        assert!(matches!(unrelated, RpcError::UnknownMethod(_)));
    }
}
