//! Persist only successful live catalogs, partitioned by credential/binary context.
//! [`crate::model_discovery`] decides when the agent is asked for a new one.
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use halterio_harness::{
    CatalogFailure, CatalogFailureCode, Harness, HarnessError, ModelCatalog, ModelContext,
};
use halterio_proto::Model;

use crate::model_discovery::{self, Ask, Outcome, Plan};

#[derive(Serialize, Deserialize)]
struct Saved {
    schema_version: u32,
    fetched_at: u64,
    binary_version: Option<String>,
    catalog: Vec<Model>,
}

fn location(root: &Path, harness: &dyn Harness, context: &ModelContext) -> PathBuf {
    let id = serde_json::to_value(harness.id()).unwrap();
    root.join("model-catalogs")
        .join(id.as_str().unwrap())
        .join(format!("{}.json", context.hash))
}
impl Saved {
    /// How long ago the agent gave this list. From the future (the clock was
    /// set back): old.
    fn age(&self) -> Duration {
        SystemTime::now()
            .duration_since(UNIX_EPOCH + Duration::from_secs(self.fetched_at))
            .unwrap_or(Duration::MAX)
    }
}
fn read(path: &Path, context: &ModelContext) -> Option<Saved> {
    let saved: Saved = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    (saved.schema_version == 1
        && saved.binary_version == context.binary_version
        && !saved.catalog.is_empty())
    .then_some(saved)
}
fn save(path: &Path, context: &ModelContext, models: &[Model]) -> std::io::Result<()> {
    if models.is_empty() {
        return Ok(());
    }
    std::fs::create_dir_all(path.parent().unwrap())?;
    let bytes = serde_json::to_vec(&Saved {
        schema_version: 1,
        fetched_at: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
        binary_version: context.binary_version.clone(),
        catalog: models.to_vec(),
    })?;
    let staging = path.with_extension(format!("{}.partial", uuid::Uuid::new_v4()));
    let result = (|| {
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&staging)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        std::fs::rename(&staging, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(staging);
    }
    result
}
pub(crate) fn unchanged(harness: &dyn Harness, context: &ModelContext) -> bool {
    harness
        .model_context()
        .ok()
        .flatten()
        .is_some_and(|now| now.hash == context.hash)
}

const CONTEXT_CHANGED: &str = "model discovery context changed; retry";

// Both the request and any background refresh retain the execution lease so
// cancellation or an early disk-cache response cannot race a binary update.
pub(crate) async fn list_with_lease(
    root: &Path,
    harness: Arc<dyn Harness>,
    ask: Ask,
    lease: Option<Arc<tokio::sync::OwnedRwLockReadGuard<()>>>,
) -> Result<ModelCatalog, HarnessError> {
    let root = root.to_path_buf();
    tokio::spawn(async move {
        let _lease = lease.clone();
        let listed = list_inner(&root, harness.clone(), ask, lease.clone()).await;
        // An account not used for a while renews its login while it answers,
        // which reads like another account's: ask once more as who it is now.
        match listed {
            Err(HarnessError::Protocol(message)) if message == CONTEXT_CHANGED => {
                list_inner(&root, harness, ask, lease).await
            }
            listed => listed,
        }
    })
    .await
    .map_err(|error| HarnessError::Protocol(format!("model discovery task failed: {error}")))?
}

#[cfg(test)]
async fn list(
    root: &Path,
    harness: Arc<dyn Harness>,
    force: bool,
) -> Result<Vec<Model>, HarnessError> {
    let ask = if force { Ask::Refresh } else { Ask::Prefetch };
    list_with_lease(root, harness, ask, None)
        .await
        .map(|catalog| catalog.models)
}

async fn list_inner(
    root: &Path,
    harness: Arc<dyn Harness>,
    ask: Ask,
    lease: Option<Arc<tokio::sync::OwnedRwLockReadGuard<()>>>,
) -> Result<ModelCatalog, HarnessError> {
    let Some(context) = harness.model_context().map_err(|error| {
        let failure = CatalogFailure::from(error);
        tracing::warn!(code = %failure.code, error = %failure, "Model discovery context unavailable");
        HarnessError::from(failure)
    })? else {
        return harness.model_catalog(ask == Ask::Refresh).await;
    };
    let path = location(root, harness.as_ref(), &context);
    let saved = read(&path, &context);
    let plan = model_discovery::plan(&path, harness.id(), ask, saved.as_ref().map(Saved::age));
    let disk = saved.map(|saved| saved.catalog);
    // `None`: the agent hasn't answered, or was left alone.
    let result = match plan {
        Plan::Saved => {
            return Ok(ModelCatalog {
                models: disk.unwrap_or_default(),
                source: "cache",
            });
        }
        Plan::Failed(failure) => Some(Outcome::Failed(failure)),
        Plan::Discover { wait } => {
            let running =
                model_discovery::discover(&path, harness.clone(), context.clone(), lease, {
                    let (path, context) = (path.clone(), context.clone());
                    move |outcome| store(&path, &context, outcome)
                });
            if wait {
                Some(running.await)
            } else {
                // The list from last time answers; the agent goes on answering behind it.
                tokio::time::timeout(Duration::from_millis(100), running)
                    .await
                    .ok()
            }
        }
    };
    if matches!(result, Some(Outcome::Changed)) || !unchanged(harness.as_ref(), &context) {
        return Err(HarnessError::Protocol(CONTEXT_CHANGED.into()));
    }
    let catalog = match result {
        Some(Outcome::Listed(catalog)) if !catalog.models.is_empty() => catalog,
        Some(Outcome::Failed(failure)) if !failure.code.allows_stale() => {
            // Claude intentionally offers its manifest even while logged out.
            if harness.id() == halterio_proto::HarnessId::ClaudeCode
                && failure.code == CatalogFailureCode::AuthRequired
            {
                ModelCatalog {
                    models: harness.fallback_models(),
                    source: "static",
                }
            } else {
                return Err(failure.into());
            }
        }
        result => {
            tracing::warn!(error = ?result, binary_path = %context.binary_path.display(), binary_version = ?context.binary_version, "Model discovery unavailable");
            match disk {
                Some(models) => ModelCatalog {
                    models,
                    source: "cache",
                },
                None => {
                    let models = harness.fallback_models();
                    if models.is_empty() {
                        return Err(HarnessError::Protocol(
                            "model catalog unavailable; retry".into(),
                        ));
                    }
                    ModelCatalog {
                        models,
                        source: "static",
                    }
                }
            }
        }
    };
    tracing::info!(harness = ?harness.id(), source = catalog.source, binary_path = %context.binary_path.display(), binary_version = ?context.binary_version, model_count = catalog.models.len(), "Model discovery");
    Ok(catalog)
}

/// Keep what the agent answered for the next time.
fn store(path: &Path, context: &ModelContext, outcome: &Outcome) {
    match outcome {
        Outcome::Listed(catalog) => {
            if (catalog.source == "live"
                || (catalog.source == "cache" && read(path, context).is_none()))
                && let Err(error) = save(path, context, &catalog.models)
            {
                tracing::warn!(%error, "Could not persist model catalog");
            }
        }
        Outcome::Failed(failure) => {
            tracing::warn!(code = %failure.code, error = %failure, "Model discovery failed");
            if !failure.code.allows_stale() {
                // A revoked credential must not be resurrected from disk on
                // the next outage, even if its file contents did not change.
                if let Err(error) = std::fs::remove_file(path)
                    && error.kind() != std::io::ErrorKind::NotFound
                {
                    tracing::warn!(%error, "Could not retire model catalog");
                }
            }
        }
        Outcome::Changed => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn context(hash: &str) -> ModelContext {
        ModelContext {
            hash: hash.into(),
            binary_path: "fixture".into(),
            binary_version: Some("1.0.0".into()),
        }
    }
    fn models() -> Vec<Model> {
        vec![Model {
            id: "live".into(),
            label: "Live".into(),
            description: None,
            reasoning_levels: vec![],
            options: vec![],
        }]
    }
    fn saved(path: &Path, context: &ModelContext) -> Option<Vec<Model>> {
        read(path, context).map(|saved| saved.catalog)
    }
    /// As if the agent had given it long ago.
    fn age(root: &Path, probe: &Probe) {
        let context = probe.model_context().unwrap().unwrap();
        let path = location(root, probe, &context);
        let mut saved = read(&path, &context).unwrap();
        saved.fetched_at -= 2 * model_discovery::FRESH.as_secs();
        std::fs::write(path, serde_json::to_vec(&saved).unwrap()).unwrap();
    }
    struct Probe {
        asked: std::sync::atomic::AtomicUsize,
        /// Agents of one test answering now, and the most there were.
        busy: Arc<[std::sync::atomic::AtomicUsize; 2]>,
        account: std::sync::atomic::AtomicUsize,
        fail: std::sync::atomic::AtomicBool,
        delay: std::sync::atomic::AtomicBool,
        forced: std::sync::atomic::AtomicBool,
        cached: std::sync::atomic::AtomicBool,
        failure: std::sync::Mutex<String>,
        harness: halterio_proto::HarnessId,
    }
    impl Probe {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                asked: 0.into(),
                busy: Arc::default(),
                account: 1.into(),
                fail: false.into(),
                delay: false.into(),
                forced: false.into(),
                cached: false.into(),
                failure: std::sync::Mutex::new("offline".into()),
                harness: halterio_proto::HarnessId::Codex,
            })
        }
    }
    use std::sync::atomic::Ordering::SeqCst;
    #[async_trait::async_trait]
    impl Harness for Probe {
        fn id(&self) -> halterio_proto::HarnessId {
            self.harness
        }
        fn display_name(&self) -> &str {
            "Fixture"
        }
        fn supports_steering(&self) -> bool {
            false
        }
        fn steering_mode(&self) -> halterio_proto::SteeringMode {
            halterio_proto::SteeringMode::TurnBoundary
        }
        fn reasoning_levels(&self) -> &[halterio_proto::ReasoningLevel] {
            &[]
        }
        fn model_context(&self) -> Result<Option<ModelContext>, HarnessError> {
            Ok(Some(context(&self.account.load(SeqCst).to_string())))
        }
        fn fallback_models(&self) -> Vec<Model> {
            let mut rows = models();
            rows[0].id = "static".into();
            rows
        }
        async fn models(&self) -> Result<Vec<Model>, HarnessError> {
            Ok(models())
        }
        async fn model_catalog(&self, force: bool) -> Result<ModelCatalog, HarnessError> {
            self.forced.store(force, SeqCst);
            self.asked.fetch_add(1, SeqCst);
            let busy = self.busy[0].fetch_add(1, SeqCst) + 1;
            self.busy[1].fetch_max(busy, SeqCst);
            if self.delay.load(SeqCst) {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            self.busy[0].fetch_sub(1, SeqCst);
            if self.fail.load(SeqCst) {
                return Err(HarnessError::Protocol(self.failure.lock().unwrap().clone()));
            }
            Ok(ModelCatalog {
                models: models(),
                source: if self.cached.load(SeqCst) {
                    "cache"
                } else {
                    "live"
                },
            })
        }
        async fn run(
            &self,
            _: halterio_proto::RunRequest,
            _: halterio_harness::RunControls,
        ) -> Result<
            futures::stream::BoxStream<'static, Result<halterio_proto::AgentEvent, HarnessError>>,
            HarnessError,
        > {
            unreachable!()
        }
    }
    #[tokio::test]
    async fn background_refresh_holds_lease_after_cached_reply() {
        let dir = tempfile::tempdir().unwrap();
        let probe = Probe::new();
        list(dir.path(), probe.clone(), false).await.unwrap();
        age(dir.path(), &probe);
        probe.delay.store(true, SeqCst);
        let gate = Arc::new(tokio::sync::RwLock::new(()));
        let lease = Arc::new(gate.clone().read_owned().await);
        list_with_lease(dir.path(), probe, Ask::Prefetch, Some(lease))
            .await
            .unwrap();
        assert!(
            gate.try_write().is_err(),
            "background probe must block updates"
        );
        let _writer = tokio::time::timeout(Duration::from_secs(10), gate.write())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn cancelled_catalog_request_holds_lease_until_probe_finishes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let probe = Probe::new();
        probe.delay.store(true, SeqCst);
        let gate = Arc::new(tokio::sync::RwLock::new(()));
        let lease = Arc::new(gate.clone().read_owned().await);
        let task = tokio::spawn({
            let probe = probe.clone();
            async move { list_with_lease(&root, probe, Ask::Refresh, Some(lease)).await }
        });
        tokio::time::timeout(Duration::from_secs(10), async {
            while !probe.forced.load(SeqCst) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        task.abort();
        let _ = task.await;
        assert!(
            gate.try_write().is_err(),
            "cancelled RPC must not unlock a running probe"
        );
        let _writer = tokio::time::timeout(Duration::from_secs(10), gate.write())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn auth_and_missing_binary_failures_retire_disk_instead_of_serving_it() {
        for message in ["not logged in", "spawn ENOENT"] {
            let dir = tempfile::tempdir().unwrap();
            let probe = Probe::new();
            list(dir.path(), probe.clone(), false).await.unwrap();
            probe.fail.store(true, SeqCst);
            *probe.failure.lock().unwrap() = message.into();
            let error = list(dir.path(), probe.clone(), true).await.unwrap_err();
            assert!(!CatalogFailure::classify(&error).allows_stale());
            let context = probe.model_context().unwrap().unwrap();
            assert!(!location(dir.path(), probe.as_ref(), &context).exists());
        }
    }
    #[tokio::test]
    async fn logged_out_claude_uses_curated_rows_instead_of_disk() {
        let dir = tempfile::tempdir().unwrap();
        let mut probe = Probe::new();
        Arc::get_mut(&mut probe).unwrap().harness = halterio_proto::HarnessId::ClaudeCode;
        list(dir.path(), probe.clone(), false).await.unwrap();
        probe.fail.store(true, SeqCst);
        *probe.failure.lock().unwrap() = "authentication required".into();
        assert_eq!(list(dir.path(), probe, true).await.unwrap()[0].id, "static");
    }

    #[tokio::test]
    async fn successful_memory_catalog_is_saved_if_disk_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let probe = Probe::new();
        probe.cached.store(true, SeqCst);
        assert_eq!(
            list(dir.path(), probe.clone(), false).await.unwrap(),
            models()
        );
        let context = probe.model_context().unwrap().unwrap();
        assert_eq!(
            saved(&location(dir.path(), probe.as_ref(), &context), &context),
            Some(models())
        );
    }

    #[tokio::test]
    async fn live_catalog_persists_and_same_context_failure_uses_disk_before_static() {
        let dir = tempfile::tempdir().unwrap();
        let probe = Probe::new();
        assert_eq!(
            list(dir.path(), probe.clone(), true).await.unwrap(),
            models()
        );
        assert!(probe.forced.load(SeqCst));
        // A fresh harness instance represents an engine restart (no memory cache).
        let restarted = Probe::new();
        age(dir.path(), &restarted);
        restarted.fail.store(true, SeqCst);
        assert_eq!(
            list(dir.path(), restarted.clone(), false).await.unwrap(),
            models()
        );
        restarted.account.store(2, SeqCst);
        assert_eq!(
            list(dir.path(), restarted, false).await.unwrap()[0].id,
            "static"
        );
        assert!(!dir.path().join("model-catalogs/codex/2.json").exists());
    }
    #[tokio::test]
    async fn slow_live_probe_returns_disk_and_finishes_in_background() {
        let dir = tempfile::tempdir().unwrap();
        let probe = Probe::new();
        let context = probe.model_context().unwrap().unwrap();
        let path = location(dir.path(), probe.as_ref(), &context);
        let mut old = models();
        old[0].id = "old-live".into();
        save(&path, &context, &old).unwrap();
        age(dir.path(), &probe);
        probe.delay.store(true, SeqCst);
        assert_eq!(list(dir.path(), probe, false).await.unwrap(), old);
        tokio::time::timeout(Duration::from_secs(10), async {
            while saved(&path, &context) != Some(models()) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }
    #[tokio::test]
    async fn a_forced_refresh_answers_with_the_new_list_not_the_saved_one() {
        let dir = tempfile::tempdir().unwrap();
        let probe = Probe::new();
        let context = probe.model_context().unwrap().unwrap();
        let mut old = models();
        old[0].id = "old-live".into();
        save(
            &location(dir.path(), probe.as_ref(), &context),
            &context,
            &old,
        )
        .unwrap();
        probe.delay.store(true, SeqCst);
        assert_eq!(
            list(dir.path(), probe.clone(), true).await.unwrap(),
            models()
        );
        // The agent can't be asked: the saved list, said to be a real one.
        probe.fail.store(true, SeqCst);
        let kept = list_with_lease(dir.path(), probe, Ask::Refresh, None)
            .await
            .unwrap();
        assert_eq!((kept.models, kept.source), (models(), "cache"));
    }
    /// What the app does when it starts, comes to the front, opens the picker.
    #[tokio::test]
    async fn a_recent_list_is_not_asked_for_again_until_somebody_wants_it() {
        let dir = tempfile::tempdir().unwrap();
        let probe = Probe::new();
        for ask in [Ask::Prefetch, Ask::Prefetch, Ask::Opened, Ask::Prefetch] {
            let listed = list_with_lease(dir.path(), probe.clone(), ask, None).await;
            assert_eq!(listed.unwrap().models, models());
        }
        assert_eq!(probe.asked.load(SeqCst), 1);
        list(dir.path(), probe.clone(), true).await.unwrap();
        assert_eq!(probe.asked.load(SeqCst), 2);
        // Another account, version or setting is another list.
        probe.account.store(2, SeqCst);
        list(dir.path(), probe.clone(), false).await.unwrap();
        assert_eq!(probe.asked.load(SeqCst), 3);
        // Old: opening the picker waits for the new one.
        age(dir.path(), &probe);
        probe.delay.store(true, SeqCst);
        let opened = list_with_lease(dir.path(), probe.clone(), Ask::Opened, None).await;
        assert_eq!(opened.unwrap().source, "live");
        assert_eq!(probe.asked.load(SeqCst), 4);
    }

    #[tokio::test]
    async fn requests_at_the_same_time_share_one_answer() {
        let dir = tempfile::tempdir().unwrap();
        let probe = Probe::new();
        probe.delay.store(true, SeqCst);
        let all = futures::future::join_all(
            [false, true, false, true].map(|force| list(dir.path(), probe.clone(), force)),
        );
        for listed in all.await {
            assert_eq!(listed.unwrap(), models());
        }
        assert_eq!(probe.asked.load(SeqCst), 1);
    }

    #[tokio::test]
    async fn two_agents_are_asked_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let busy: Arc<[std::sync::atomic::AtomicUsize; 2]> = Arc::default();
        let probes = [1, 2, 3, 4, 5].map(|account| {
            let mut probe = Probe::new();
            Arc::get_mut(&mut probe).unwrap().busy = busy.clone();
            probe.account.store(account, SeqCst);
            probe.delay.store(true, SeqCst);
            probe
        });
        let all = probes
            .iter()
            .map(|probe| list(dir.path(), probe.clone(), true));
        for listed in futures::future::join_all(all).await {
            assert_eq!(listed.unwrap(), models());
        }
        assert!(busy[1].load(SeqCst) <= 2);
        assert!(probes.iter().all(|probe| probe.asked.load(SeqCst) == 1));
    }

    /// The only test that signs in as this agent or finishes a turn with it:
    /// both count for the whole engine.
    #[tokio::test]
    async fn a_signed_out_agent_is_left_alone_until_a_sign_in() {
        let dir = tempfile::tempdir().unwrap();
        let mut probe = Probe::new();
        Arc::get_mut(&mut probe).unwrap().harness = halterio_proto::HarnessId::OhMyPi;
        probe.fail.store(true, SeqCst);
        *probe.failure.lock().unwrap() = "authentication required".into();
        for _ in 0..5 {
            let error = list(dir.path(), probe.clone(), false).await.unwrap_err();
            assert_eq!(
                CatalogFailure::classify(&error),
                CatalogFailureCode::AuthRequired
            );
        }
        assert_eq!(probe.asked.load(SeqCst), 1);
        // Another agent's turn says nothing; one of its own means a sign-in
        // the engine wasn't told of.
        model_discovery::worked(halterio_proto::HarnessId::Pi);
        list(dir.path(), probe.clone(), false).await.unwrap_err();
        assert_eq!(probe.asked.load(SeqCst), 1);
        model_discovery::worked(probe.harness);
        list(dir.path(), probe.clone(), false).await.unwrap_err();
        assert_eq!(probe.asked.load(SeqCst), 2);

        probe.fail.store(false, SeqCst);
        model_discovery::credentials_changed(probe.harness);
        assert_eq!(
            list(dir.path(), probe.clone(), false).await.unwrap(),
            models()
        );
        // The next sign-in may bring another plan's models, recent list or not.
        model_discovery::credentials_changed(probe.harness);
        list(dir.path(), probe.clone(), false).await.unwrap();
        list(dir.path(), probe.clone(), false).await.unwrap();
        assert_eq!(probe.asked.load(SeqCst), 4);
    }

    #[tokio::test]
    async fn account_swap_during_probe_never_publishes_or_persists_old_account() {
        let dir = tempfile::tempdir().unwrap();
        let probe = Probe::new();
        probe.delay.store(true, SeqCst);
        let swap = async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            probe.account.store(2, SeqCst);
        };
        let (result, _) = tokio::join!(list(dir.path(), probe.clone(), false), swap);
        // Asked again, as the account it is now.
        assert_eq!(result.unwrap(), models());
        assert!(!dir.path().join("model-catalogs/codex/1.json").exists());
        assert!(dir.path().join("model-catalogs/codex/2.json").exists());
    }

    /// A Codex token that is due is renewed while the models are asked for.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_account_that_renews_its_login_while_asked_still_lists_its_models() {
        use std::os::unix::fs::PermissionsExt;
        const CODEX: &str = r#"#!/usr/bin/python3
import json, os, pathlib, sys
if '--version' in sys.argv:
    print('codex 1.2.3')
    sys.exit(0)
login = pathlib.Path(os.environ['CODEX_HOME']) / 'auth.json'
for line in sys.stdin:
    request = json.loads(line)
    if 'id' not in request: continue
    result = {}
    if request['method'] == 'model/list':
        login.write_text('renewed')
        result = {'data': [{'model': 'team-model', 'hidden': False}], 'nextCursor': None}
    print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result}), flush=True)
"#;
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("codex");
        std::fs::write(&binary, CODEX).unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
        let home = dir.path().join("work");
        std::fs::create_dir(&home).unwrap();
        std::fs::write(home.join("auth.json"), "due").unwrap();
        let codex = halterio_harness::CodexHarness::new()
            .with_executable(&binary)
            .for_account_home(&home)
            .unwrap();
        let listed = list_with_lease(dir.path(), codex, Ask::Prefetch, None)
            .await
            .unwrap();
        assert_eq!(
            (listed.models[0].id.as_str(), listed.source),
            ("team-model", "live")
        );
    }

    #[test]
    fn saved_catalog_roundtrip_rejects_corrupt_empty_and_future_schemas() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.json");
        let context = context("first");
        assert!(read(&path, &context).is_none());
        save(&path, &context, &models()).unwrap();
        assert_eq!(saved(&path, &context), Some(models()));
        let mut wrong = context.clone();
        wrong.binary_version = Some("2.0.0".into());
        assert!(read(&path, &wrong).is_none());
        for value in ["broken".to_owned(), serde_json::json!({"schema_version":2,"fetched_at":0,"binary_version":"1.0.0","catalog":models()}).to_string(), serde_json::json!({"schema_version":1,"fetched_at":0,"binary_version":"1.0.0","catalog":[]}).to_string()] {
            std::fs::write(&path, value).unwrap(); assert!(read(&path, &context).is_none());
        }
    }
}
