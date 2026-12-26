//! The sandbox's engine side (docs/design/cloud-sandboxes.md): the
//! `CloudSandboxEngine*` RPCs the host that paired with it calls, over Direct
//! Link with scope `terminal`. Everything lives under
//! `{data}/cloud-sandbox/side/<session>/`: `repo/` (the checkout), `uploads/`
//! (bundles on their way in) and `runs/` (each run's output and exit).
//!
//! It answers only on an engine that is a sandbox: the edge creates the
//! machine with `HALTERIO_CLOUD_SANDBOX=<id>`, and the installer writes it
//! into the engine's systemd unit, so it survives restarts and resumes
//! (review finding 12). On a person's own computer a device with `terminal`
//! could otherwise run headless commands through `CloudSandboxEngineExec`.
//! Tests turn it on with [`SandboxSide::act_as_sandbox`].

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use base64::Engine as _;
use futures::StreamExt;
use halterio_rpc::{RpcError, RpcReply, methods, parse_params};
use serde::Deserialize;
use serde_json::{Value, json};

use super::exec::{Runs, Spec};
use super::git;

/// Biggest bundle a sync may send.
const MAX_UPLOAD: u64 = 8 * 1024 * 1024 * 1024;
/// Biggest patch a run's changes may make; past it the files are listed but
/// nothing comes back. It travels in [`PATCH_CHUNK`]s, so it isn't bound by
/// Direct Link's 16 MiB envelope.
pub const MAX_PATCH: usize = 64 * 1024 * 1024;
/// Bytes of patch per `CloudSandboxEngineChanges` reply when the host asks
/// in chunks (base64 makes it a third bigger).
pub const PATCH_CHUNK: usize = 4 * 1024 * 1024;
/// The environment variable that makes an engine a sandbox.
pub const SANDBOX_ENV: &str = "HALTERIO_CLOUD_SANDBOX";
/// What every other engine answers.
pub const NOT_A_SANDBOX: &str = "this engine isn’t a Cloud sandbox";
/// The host's excludes a checkout writes to `.git/info/exclude`, at most.
const MAX_EXCLUDE: usize = 256 * 1024;
/// Bytes per output item on a follow stream.
const FOLLOW_CHUNK: usize = 64 * 1024;

pub(crate) fn handles(method: &str) -> bool {
    matches!(
        method,
        methods::CLOUD_SANDBOX_ENGINE_PUT
            | methods::CLOUD_SANDBOX_ENGINE_HEAD
            | methods::CLOUD_SANDBOX_ENGINE_CHECKOUT
            | methods::CLOUD_SANDBOX_ENGINE_EXEC
            | methods::CLOUD_SANDBOX_ENGINE_FOLLOW
            | methods::CLOUD_SANDBOX_ENGINE_KILL
            | methods::CLOUD_SANDBOX_ENGINE_CHANGES
    )
}

/// One engine's sandbox side. Clones share its runs.
#[derive(Clone)]
pub struct SandboxSide {
    root: PathBuf,
    runs: Runs,
    /// Whether this engine is a sandbox ([`SANDBOX_ENV`]).
    enabled: Arc<AtomicBool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Put {
    session: String,
    upload: String,
    offset: u64,
    data: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Session {
    session: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Checkout {
    session: String,
    #[serde(default)]
    upload: Option<String>,
    commit: String,
    /// The host's own excludes (`core.excludesFile`, `.git/info/exclude`),
    /// for this checkout's `.git/info/exclude`: files only the host ignores
    /// are ignored here too, so they never come back as new files.
    #[serde(default)]
    exclude: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Exec {
    session: String,
    run_id: String,
    command: String,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    env: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    timeout_secs: Option<u64>,
    /// A background run lives as long as its process group; a blocking one
    /// ends with its shell (`exec::supervise`).
    #[serde(default)]
    background: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Follow {
    session: String,
    run_id: String,
    #[serde(default)]
    offset: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Kill {
    session: String,
    run_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Changes {
    session: String,
    base: String,
    /// Asking in chunks: `limit` bytes of the patch from `offset`. Offset 0
    /// reads the changes and keeps the patch for the calls after it.
    /// Without `limit`, the whole patch in one reply (hosts before chunks).
    #[serde(default)]
    offset: u64,
    #[serde(default)]
    limit: Option<usize>,
}

fn failed(message: impl Into<String>) -> RpcError {
    RpcError::Failed(message.into())
}

fn safe_id(id: &str, what: &str) -> Result<String, RpcError> {
    if id.is_empty()
        || id.len() > 96
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(RpcError::BadParams(format!(
            "{what} is letters, digits, - and _"
        )));
    }
    Ok(id.to_string())
}

impl SandboxSide {
    /// Under `data_dir/cloud-sandbox/side`.
    /// Under `data_dir/cloud-sandbox/side`, answering only when this engine
    /// is a sandbox ([`SANDBOX_ENV`]).
    pub fn new(data_dir: &Path) -> Self {
        let side = Self::at(data_dir.join("cloud-sandbox").join("side"), Runs::default());
        let is_sandbox = std::env::var(SANDBOX_ENV).is_ok_and(|id| !id.trim().is_empty());
        side.enabled.store(is_sandbox, Ordering::SeqCst);
        side
    }

    /// At `root`, answering (tests, and the in-process link).
    pub fn at(root: PathBuf, runs: Runs) -> Self {
        Self {
            root,
            runs,
            enabled: Arc::new(AtomicBool::new(true)),
        }
    }

    /// Answer the sandbox RPCs on an engine that isn't a sandbox: for tests
    /// that play one with an ordinary engine.
    pub fn act_as_sandbox(&self) {
        self.enabled.store(true, Ordering::SeqCst);
    }

    /// Whether this engine answers the sandbox RPCs.
    pub fn is_sandbox(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    fn session_dir(&self, session: &str) -> PathBuf {
        self.root.join(git::safe_name(session))
    }

    fn repo(&self, session: &str) -> PathBuf {
        self.session_dir(session).join("repo")
    }

    fn runs_dir(&self, session: &str) -> PathBuf {
        self.session_dir(session).join("runs")
    }

    fn upload_path(&self, session: &str, upload: &str) -> Result<PathBuf, RpcError> {
        Ok(self
            .session_dir(session)
            .join("uploads")
            .join(format!("{}.bundle", safe_id(upload, "upload")?)))
    }

    /// The session's live runs, if any.
    fn live_run(&self, session: &str) -> Option<String> {
        self.live_runs(session).into_iter().next()
    }

    /// Every live run of the session.
    fn live_runs(&self, session: &str) -> Vec<String> {
        let dir = self.runs_dir(session);
        let names: Vec<String> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                entry
                    .file_name()
                    .to_str()?
                    .strip_suffix(".log")
                    .map(str::to_owned)
            })
            .collect();
        names
            .iter()
            .filter(|name| self.runs.any_live(std::iter::once(name.as_str())).is_some())
            .cloned()
            .collect()
    }

    fn changes_cache(&self, session: &str) -> PathBuf {
        self.session_dir(session).join("changes.patch")
    }

    pub async fn dispatch(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
        if !self.is_sandbox() {
            return Err(failed(NOT_A_SANDBOX));
        }
        match method {
            methods::CLOUD_SANDBOX_ENGINE_PUT => {
                let p: Put = parse_params(params)?;
                let path = self.upload_path(&p.session, &p.upload)?;
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(p.data.as_bytes())
                    .map_err(|e| RpcError::BadParams(format!("data: {e}")))?;
                let received = put_chunk(&path, p.offset, &bytes)?;
                RpcReply::value(&json!({ "received": received }))
            }
            methods::CLOUD_SANDBOX_ENGINE_HEAD => {
                let p: Session = parse_params(params)?;
                let head = git::head(&self.repo(&p.session)).await;
                // The runs alive here, so a host that lost track of one (a
                // network drop, a restart) follows it again (finding 10).
                let live = self.live_runs(&p.session);
                RpcReply::value(&json!({ "head": head, "live": live }))
            }
            methods::CLOUD_SANDBOX_ENGINE_CHECKOUT => {
                let p: Checkout = parse_params(params)?;
                if let Some(run) = self.live_run(&p.session) {
                    return Err(failed(format!(
                        "run {run} is still going; stop it before syncing"
                    )));
                }
                let repo = self.repo(&p.session);
                git::ensure_repo(&repo).await.map_err(failed)?;
                if let Some(exclude) = &p.exclude {
                    write_exclude(&repo, exclude).map_err(failed)?;
                }
                if let Some(upload) = &p.upload {
                    let path = self.upload_path(&p.session, upload)?;
                    let fetched = git::fetch_bundle(&repo, &path).await;
                    let _ = std::fs::remove_file(&path);
                    fetched.map_err(failed)?;
                }
                let removed = git::checkout(&repo, &p.commit).await.map_err(failed)?;
                RpcReply::value(&json!({ "head": p.commit, "removed": removed }))
            }
            methods::CLOUD_SANDBOX_ENGINE_EXEC => {
                let p: Exec = parse_params(params)?;
                let run_id = safe_id(&p.run_id, "runId")?;
                let repo = self.repo(&p.session);
                if !repo.is_dir() {
                    return Err(failed("nothing is synced to this sandbox yet"));
                }
                let cwd = inside(&repo, p.cwd.as_deref().unwrap_or(""))?;
                let timeout = Duration::from_secs(
                    p.timeout_secs
                        .unwrap_or(halterio_proto::cloud_sandbox::DEFAULT_TIMEOUT_SECS)
                        .clamp(1, halterio_proto::cloud_sandbox::MAX_BACKGROUND_SECS),
                );
                let pid = self
                    .runs
                    .start(
                        &self.runs_dir(&p.session),
                        Spec {
                            run_id: run_id.clone(),
                            command: p.command,
                            cwd,
                            env: p.env.into_iter().collect(),
                            timeout,
                            background: p.background,
                        },
                    )
                    .map_err(failed)?;
                RpcReply::value(&json!({ "runId": run_id, "pid": pid }))
            }
            methods::CLOUD_SANDBOX_ENGINE_FOLLOW => {
                let p: Follow = parse_params(params)?;
                let run_id = safe_id(&p.run_id, "runId")?;
                let watch = self
                    .runs
                    .watch(&self.runs_dir(&p.session), &run_id)
                    .ok_or_else(|| failed(format!("no run {run_id} here")))?;
                Ok(RpcReply::Stream(follow(watch, p.offset).boxed()))
            }
            methods::CLOUD_SANDBOX_ENGINE_KILL => {
                let p: Kill = parse_params(params)?;
                let killed = self.runs.stop(&safe_id(&p.run_id, "runId")?);
                let _ = p.session;
                RpcReply::value(&json!({ "killed": killed }))
            }
            methods::CLOUD_SANDBOX_ENGINE_CHANGES => {
                let p: Changes = parse_params(params)?;
                let repo = self.repo(&p.session);
                let Some(limit) = p.limit else {
                    let (files, patch) = git::changes(&repo, &p.base).await.map_err(failed)?;
                    let bytes = patch.len();
                    let patch = (bytes <= MAX_PATCH)
                        .then(|| base64::engine::general_purpose::STANDARD.encode(&patch));
                    return RpcReply::value(
                        &json!({ "files": files, "patch": patch, "bytes": bytes }),
                    );
                };
                let limit = limit.clamp(1, PATCH_CHUNK);
                let cache = self.changes_cache(&p.session);
                let mut reply = json!({});
                let patch = if p.offset == 0 {
                    let (files, patch) = git::changes(&repo, &p.base).await.map_err(failed)?;
                    use sha2::Digest as _;
                    let digest = sha2::Sha256::digest(&patch);
                    reply["files"] = json!(files);
                    reply["sha256"] = json!(hex_lower(&digest));
                    if patch.len() <= MAX_PATCH {
                        std::fs::write(&cache, &patch)
                            .map_err(|e| failed(format!("keeping the changes: {e}")))?;
                    }
                    patch
                } else {
                    std::fs::read(&cache)
                        .map_err(|_| failed("the changes aren’t kept here any more; start over"))?
                };
                let bytes = patch.len();
                reply["bytes"] = json!(bytes);
                reply["offset"] = json!(p.offset);
                if bytes <= MAX_PATCH {
                    let start = (p.offset as usize).min(bytes);
                    let end = (start + limit).min(bytes);
                    reply["patch"] =
                        json!(base64::engine::general_purpose::STANDARD.encode(&patch[start..end]));
                    if end >= bytes {
                        let _ = std::fs::remove_file(&cache);
                    }
                }
                RpcReply::value(&reply)
            }
            _ => Err(RpcError::Failed(format!("unknown method {method}"))),
        }
    }
}

fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The host's excludes as this checkout's `.git/info/exclude`.
fn write_exclude(repo: &Path, exclude: &str) -> Result<(), String> {
    let mut text: String = exclude.chars().filter(|c| *c != '\0').collect();
    if text.len() > MAX_EXCLUDE {
        let mut cut = MAX_EXCLUDE;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
    }
    let info = repo.join(".git").join("info");
    std::fs::create_dir_all(&info).map_err(|e| format!("{}: {e}", info.display()))?;
    std::fs::write(info.join("exclude"), text).map_err(|e| format!("writing the excludes: {e}"))
}

/// `rel` under `repo`, refusing anything that climbs out of it.
fn inside(repo: &Path, rel: &str) -> Result<PathBuf, RpcError> {
    let rel = rel.trim().trim_start_matches('/');
    let mut path = repo.to_path_buf();
    for part in Path::new(rel).components() {
        match part {
            std::path::Component::Normal(part) => path.push(part),
            std::path::Component::CurDir => {}
            _ => {
                return Err(RpcError::BadParams(
                    "cwd is a folder inside the session’s files".into(),
                ));
            }
        }
    }
    if !path.is_dir() {
        return Err(failed(format!(
            "{rel} isn’t a folder in the session’s files"
        )));
    }
    Ok(path)
}

/// Write `bytes` at `offset` of `path`: offset 0 starts the file over, any
/// other must be where the file ends. The file's size after.
fn put_chunk(path: &Path, offset: u64, bytes: &[u8]) -> Result<u64, RpcError> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| failed(format!("{}: {e}", dir.display())))?;
    }
    let size = if offset == 0 {
        0
    } else {
        std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
    };
    if offset != size {
        return Err(failed(format!(
            "chunk at {offset} but {size} bytes are here; start over"
        )));
    }
    if size + bytes.len() as u64 > MAX_UPLOAD {
        return Err(failed("the session’s files are too big to sync"));
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(offset != 0)
        .truncate(offset == 0)
        .open(path)
        .map_err(|e| failed(format!("{}: {e}", path.display())))?;
    file.write_all(bytes)
        .map_err(|e| failed(format!("writing the files: {e}")))?;
    Ok(size + bytes.len() as u64)
}

/// The output from `offset` as it comes, then the exit.
fn follow(watch: super::exec::Watch, offset: u64) -> impl futures::Stream<Item = Value> {
    futures::stream::unfold(
        (watch, offset, false),
        |(mut watch, mut offset, done)| async move {
            if done {
                return None;
            }
            loop {
                let chunk = watch.read(offset, FOLLOW_CHUNK).await.unwrap_or_default();
                if !chunk.is_empty() {
                    let at = offset;
                    offset += chunk.len() as u64;
                    let item = json!({
                        "event": "output",
                        "offset": at,
                        "data": base64::engine::general_purpose::STANDARD.encode(&chunk),
                    });
                    return Some((item, (watch, offset, false)));
                }
                let exit = watch.exit.borrow().clone();
                if let Some(exit) = exit {
                    // Everything kept is read; the rest was past the cap.
                    let mut item = serde_json::to_value(&exit).unwrap_or_default();
                    item["event"] = json!("exit");
                    return Some((item, (watch, offset, true)));
                }
                tokio::select! {
                    _ = watch.bytes.changed() => {}
                    _ = watch.exit.changed() => {}
                    () = tokio::time::sleep(Duration::from_secs(5)) => {}
                }
            }
        },
    )
}

#[async_trait::async_trait]
impl halterio_rpc::RpcService for SandboxSide {
    async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
        self.dispatch(method, params).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review finding 12: a person's own computer doesn't run sandbox
    /// commands for a device with `terminal`.
    #[tokio::test]
    async fn an_engine_that_isnt_a_sandbox_refuses_the_sandbox_rpcs() {
        let dir = tempfile::tempdir().unwrap();
        // SAFETY: this test binary's only reader of the variable is `new`.
        unsafe { std::env::remove_var(SANDBOX_ENV) };
        let side = SandboxSide::new(dir.path());
        assert!(!side.is_sandbox());
        for method in [
            methods::CLOUD_SANDBOX_ENGINE_EXEC,
            methods::CLOUD_SANDBOX_ENGINE_HEAD,
            methods::CLOUD_SANDBOX_ENGINE_PUT,
        ] {
            let refused = side
                .dispatch(
                    method,
                    json!({ "session": "s", "runId": "r-1", "command": "id" }),
                )
                .await
                .map(|_| ())
                .unwrap_err();
            assert!(refused.to_string().contains(NOT_A_SANDBOX), "{refused}");
        }
        assert!(!dir.path().join("cloud-sandbox").exists());
        side.act_as_sandbox();
        assert!(
            side.dispatch(
                methods::CLOUD_SANDBOX_ENGINE_HEAD,
                json!({ "session": "s" })
            )
            .await
            .is_ok()
        );
    }

    #[test]
    fn chunks_must_arrive_in_order_and_cwd_stays_inside() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("u").join("a.bundle");
        assert_eq!(put_chunk(&path, 0, b"abc").unwrap(), 3);
        assert_eq!(put_chunk(&path, 3, b"de").unwrap(), 5);
        assert!(put_chunk(&path, 9, b"x").is_err());
        assert_eq!(put_chunk(&path, 0, b"z").unwrap(), 1);

        std::fs::create_dir_all(dir.path().join("sub")).unwrap();
        assert_eq!(inside(dir.path(), "sub").unwrap(), dir.path().join("sub"));
        assert_eq!(inside(dir.path(), "").unwrap(), dir.path());
        assert!(inside(dir.path(), "../etc").is_err());
        assert!(inside(dir.path(), "missing").is_err());
        assert!(safe_id("r-1_a", "x").is_ok());
        assert!(safe_id("../r", "x").is_err());
    }
}
