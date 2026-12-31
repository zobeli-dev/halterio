//! Settings → Storage (IM25) in a real engine over the in-memory RPC
//! transport, with real git worktrees: what `GetStorageUsage` measures and
//! whom each worktree belongs to, and that `CleanUpStorage` removes only
//! clean worktrees of settled sessions that aren't working and of sessions
//! this engine saw deleted for good, the journals of sessions that are gone
//! and abandoned upload staging, and keeps the rest with a reason. A
//! worktree in the folder that no session here knows (another Halterio's on
//! the same computer, say) is never offered.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;
use halterio_doc::SessionCommandPayload;
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_proto::storage::{CleanupRequest, CleanupResult, StorageUsage, WorktreeOwner};
use halterio_proto::{
    AgentEvent, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel, SteeringMode,
};
use halterio_rpc::methods;
use serde_json::json;

/// Starts a turn and works on it until the engine stops it.
struct Endless;

#[async_trait]
impl Harness for Endless {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Endless"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::StepBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[ReasoningLevel::Medium]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let started = AgentEvent::SessionStarted {
            harness: HarnessId::Mock,
            model: "mock-1".into(),
            tools: vec![],
            cwd: request.cwd.clone(),
            session_id: "endless".into(),
            assistant_message_id: uuid::Uuid::new_v4().to_string(),
        };
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<AgentEvent, HarnessError>>(8);
        let interrupt = controls.interrupt.clone();
        tokio::spawn(async move {
            let _ = tx.send(Ok(started)).await;
            interrupt.cancelled().await;
        });
        Ok(futures::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|event| (event, rx))
        })
        .boxed())
    }
}

async fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(tokio::time::Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

const SPACE: &str = "space-storage";
const PAYLOAD: usize = 200_000;

async fn git(cwd: &Path, args: &[&str]) -> String {
    let output = tokio::process::Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "test@test")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "test@test")
        .output()
        .await
        .expect("git spawns");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn same(a: &str, b: &Path) -> bool {
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    canonical(Path::new(a)) == canonical(b)
}

fn age(path: &Path, by: Duration) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::now() - by)
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn storage_measures_and_cleans_up_only_what_is_safe() {
    let tmp = tempfile::tempdir().unwrap();
    // The only test in this binary: the worktree root comes from the env.
    let root = tmp.path().join("worktrees");
    unsafe { std::env::set_var("HALTERIO_WORKTREES_DIR", &root) };
    let data = tmp.path().join("data");
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(Endless));
    let core = EngineCore::assemble(
        &data,
        Arc::new(registry),
        HarnessId::Mock,
        None,
    )
    .expect("engine assembles");
    let client = halterio_rpc::memory_client(core.rpc_service());

    let repo = tmp.path().join("demo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]).await;
    std::fs::write(repo.join("payload.bin"), vec![7u8; PAYLOAD]).unwrap();
    git(&repo, &["add", "."]).await;
    git(&repo, &["commit", "-m", "initial"]).await;
    core.workspace
        .create_space(SPACE, &core.device_id, &repo.to_string_lossy(), None, true)
        .expect("space");

    let mut worktrees: Vec<PathBuf> = Vec::new();
    for _ in 0..8 {
        let worktree = core
            .repos
            .create_worktree(&repo, "main")
            .await
            .expect("worktree");
        worktrees.push(PathBuf::from(worktree.path));
    }
    let [active, settled, dirty, orphan, deleted, unmerged, purged, busy] =
        worktrees.clone().try_into().unwrap();
    let purged_branch = git(&purged, &["branch", "--show-current"]).await;
    let settled_branch = git(&settled, &["branch", "--show-current"]).await;

    let chat = |id: &str, cwd: &Path| {
        json!({"op": "createChat", "chatId": id, "spaceId": SPACE,
            "cwd": cwd.to_string_lossy(),
            "config": {"harness": "mock", "model": "mock-1", "reasoning": null,
                "sandbox": "workspace-write"}})
    };
    for (id, cwd) in [
        ("c-active", &active),
        ("c-settled", &settled),
        ("c-dirty", &dirty),
        ("c-deleted", &deleted),
        ("c-unmerged", &unmerged),
        ("c-purged", &purged),
        ("c-busy", &busy),
    ] {
        client.call(methods::MUTATE, chat(id, cwd)).await.unwrap();
    }
    // A settled session still works: settling doesn't stop it.
    let command = serde_json::to_value(SessionCommandPayload::Run {
        request: RunRequest {
            account: None,
            mcp: None,
            prompt: "Work".into(),
            harness: None,
            model: None,
            reasoning: None,
            model_options: Default::default(),
            cwd: busy.to_string_lossy().into_owned(),
            sandbox: SandboxLevel::WorkspaceWrite,
            auto_approve: true,
            attachments: Vec::new(),
            worktree: None,
            resume: None,
            env: Default::default(),
        },
        message_id: uuid::Uuid::new_v4().to_string(),
    })
    .unwrap();
    client
        .call(
            methods::QUEUE_COMMAND,
            json!({"chatId": "c-busy", "command": command}),
        )
        .await
        .unwrap();
    wait_until("the turn didn't start", || {
        core.sessions.turn_in_flight("c-busy")
    })
    .await;
    for id in ["c-settled", "c-dirty", "c-unmerged", "c-busy"] {
        client
            .call(
                methods::MUTATE,
                json!({"op": "setChatArchived", "chatId": id, "archived": true}),
            )
            .await
            .unwrap();
    }
    for id in ["c-deleted", "c-purged"] {
        client
            .call(methods::MUTATE, json!({"op": "trashChat", "chatId": id}))
            .await
            .unwrap();
    }
    // Recently deleted keeps the worktree, for Restore.
    let trashed: StorageUsage = serde_json::from_value(
        client
            .call(methods::GET_STORAGE_USAGE, json!({}))
            .await
            .expect("GetStorageUsage"),
    )
    .unwrap();
    let before_purge = trashed
        .worktrees
        .iter()
        .find(|w| same(&w.path, &purged))
        .unwrap();
    assert_eq!(before_purge.owner, WorktreeOwner::RecentlyDeleted);
    assert!(!before_purge.removable());
    // Delete now: this engine saw the session deleted, so its worktree
    // counts as gone.
    client
        .call(
            methods::MUTATE,
            json!({"op": "purgeChat", "chatId": "c-purged"}),
        )
        .await
        .unwrap();
    assert!(core.workspace.chat("c-purged").unwrap().is_none());
    std::fs::write(dirty.join("notes.txt"), "not committed\n").unwrap();
    std::fs::write(unmerged.join("work.txt"), "committed here only\n").unwrap();
    git(&unmerged, &["add", "."]).await;
    git(&unmerged, &["commit", "-m", "lonely"]).await;

    // Journals: one of a session that exists, one of a session gone for good.
    let journals = core.sessions.run_journal().dir().to_path_buf();
    std::fs::write(journals.join("c-settled.jsonl"), "{}\n").unwrap();
    std::fs::write(journals.join("gone-session.jsonl"), vec![b'x'; 5_000]).unwrap();
    std::fs::write(journals.join("gone-session.resume"), "1 0").unwrap();
    // Upload staging: one abandoned an hour ago, one still arriving.
    let staging = core.uploads.dir().join("tmp");
    for name in ["old-upload", "fresh-upload"] {
        std::fs::create_dir_all(staging.join(name)).unwrap();
        std::fs::write(staging.join(name).join("0"), vec![0u8; 3_000]).unwrap();
    }
    age(
        &staging.join("old-upload").join("0"),
        Duration::from_secs(3600),
    );

    // A gone session's worktree that changed a moment ago stays.
    let fresh: StorageUsage = serde_json::from_value(
        client
            .call(methods::GET_STORAGE_USAGE, json!({}))
            .await
            .expect("GetStorageUsage"),
    )
    .unwrap();
    let fresh_purged = fresh
        .worktrees
        .iter()
        .find(|w| same(&w.path, &purged))
        .unwrap();
    assert_eq!(fresh_purged.owner, WorktreeOwner::Gone);
    assert_eq!(fresh_purged.session_id.as_deref(), Some("c-purged"));
    assert_eq!(
        fresh_purged.kept.as_deref(),
        Some("Made a moment ago; a session may be starting in it")
    );
    for old in [&orphan, &purged] {
        std::fs::File::open(old)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(3600))
            .unwrap();
    }

    // ── Measure ─────────────────────────────────────────────────────────
    let usage: StorageUsage = serde_json::from_value(
        client
            .call(methods::GET_STORAGE_USAGE, json!({}))
            .await
            .expect("GetStorageUsage"),
    )
    .unwrap();
    assert!(usage.in_sync, "a local profile has nothing to wait for");
    assert!(usage.database.bytes > 0, "{:?}", usage.database);
    assert!(usage.journals.bytes >= 5_000);
    assert_eq!(
        usage.orphan_journals.count, 1,
        "{:?}",
        usage.orphan_journals
    );
    assert!(usage.orphan_journals.bytes >= 5_000);
    assert_eq!(usage.upload_staging.count, 1);
    assert_eq!(usage.upload_staging.bytes, 3_000);
    assert!(usage.uploads.bytes >= 6_000);
    assert_eq!(usage.worktrees.len(), 8, "{:#?}", usage.worktrees);
    let row = |path: &Path| {
        usage
            .worktrees
            .iter()
            .find(|w| same(&w.path, path))
            .unwrap_or_else(|| panic!("{} not listed: {:#?}", path.display(), usage.worktrees))
    };
    for path in &worktrees {
        assert!(row(path).bytes >= PAYLOAD as u64, "{:?}", row(path));
    }
    assert_eq!(row(&active).owner, WorktreeOwner::Active);
    assert_eq!(row(&active).session_id.as_deref(), Some("c-active"));
    assert!(!row(&active).removable());
    assert_eq!(row(&settled).owner, WorktreeOwner::Settled);
    assert!(row(&settled).removable(), "{:?}", row(&settled));
    assert_eq!(
        row(&settled).branch.as_deref(),
        Some(settled_branch.as_str())
    );
    assert_eq!(row(&dirty).owner, WorktreeOwner::Settled);
    assert_eq!(
        row(&dirty).kept.as_deref(),
        Some("It has uncommitted changes")
    );
    assert_eq!(row(&unmerged).owner, WorktreeOwner::Settled);
    assert_eq!(
        row(&unmerged).kept.as_deref(),
        Some("1 commit isn\u{2019}t on any other branch")
    );
    assert_eq!(row(&deleted).owner, WorktreeOwner::RecentlyDeleted);
    assert!(!row(&deleted).removable());
    assert_eq!(row(&purged).owner, WorktreeOwner::Gone);
    assert!(row(&purged).removable(), "{:?}", row(&purged));
    // Under the worktree folder, clean, an hour old, but no session here
    // ever had it: it may be another Halterio's on this computer.
    assert_eq!(row(&orphan).owner, WorktreeOwner::Unknown);
    assert_eq!(
        row(&orphan).kept.as_deref(),
        Some("No session here knows it")
    );
    assert!(!row(&orphan).removable());
    assert_eq!(row(&busy).owner, WorktreeOwner::Settled);
    assert_eq!(
        row(&busy).kept.as_deref(),
        Some("Its session is still working")
    );
    assert!(!row(&busy).removable());

    // Measuring removed nothing.
    assert!(worktrees.iter().all(|w| w.exists()));
    assert!(journals.join("gone-session.jsonl").exists());
    assert!(staging.join("old-upload").exists());

    // ── Clean up, asking for every worktree: the engine still says no ────
    let request = CleanupRequest {
        worktrees: worktrees
            .iter()
            .map(|w| w.to_string_lossy().into_owned())
            .chain(["/nowhere/at/all".to_string()])
            .collect(),
        journals: true,
        upload_staging: true,
        database: true,
        // The real folder: this test has no adapters directory of its own.
        unused_installs: false,
    };
    let offered = usage.cleanup_request();
    assert_eq!(offered.worktrees.len(), 2, "{offered:?}");
    let result: CleanupResult = serde_json::from_value(
        client
            .call(
                methods::CLEAN_UP_STORAGE,
                serde_json::to_value(&request).unwrap(),
            )
            .await
            .expect("CleanUpStorage"),
    )
    .unwrap();
    let removed: Vec<&str> = result
        .removed_worktrees
        .iter()
        .map(String::as_str)
        .collect();
    assert_eq!(removed.len(), 2, "{result:#?}");
    assert!(removed.iter().any(|p| same(p, &settled)));
    assert!(removed.iter().any(|p| same(p, &purged)));
    assert!(!settled.exists() && !purged.exists());
    for kept in [&active, &dirty, &deleted, &unmerged, &orphan, &busy] {
        assert!(kept.exists(), "{} was removed", kept.display());
        assert!(
            result.kept_worktrees.iter().any(|k| same(&k.path, kept)),
            "{} not reported kept: {result:#?}",
            kept.display()
        );
    }
    let reason = |path: &Path| {
        result
            .kept_worktrees
            .iter()
            .find(|k| same(&k.path, path))
            .map(|k| k.reason.clone())
            .unwrap()
    };
    assert_eq!(reason(&dirty), "It has uncommitted changes");
    assert_eq!(reason(&active), "A session works in it");
    assert_eq!(reason(&deleted), "Its session is in Recently deleted");
    assert_eq!(reason(&orphan), "No session here knows it");
    assert_eq!(reason(&busy), "Its session is still working");
    assert!(core.sessions.turn_in_flight("c-busy"));
    // The record of deleted sessions' worktrees forgets what's removed.
    let book = std::fs::read_to_string(
        journals.parent().unwrap().join("deleted-worktrees.json"),
    )
    .unwrap_or_default();
    assert!(!book.contains("c-purged"), "{book}");
    assert!(
        result
            .kept_worktrees
            .iter()
            .any(|k| k.path == "/nowhere/at/all")
    );
    // Halterio's branches went with them; the dirty one's stays.
    let branches = git(&repo, &["branch", "--list", "halterio/*"]).await;
    assert!(!branches.contains(&purged_branch), "{branches}");
    assert!(!branches.contains(&settled_branch), "{branches}");
    assert_eq!(branches.lines().count(), 6, "{branches}");

    assert_eq!(result.removed_journals, 1);
    assert!(!journals.join("gone-session.jsonl").exists());
    assert!(!journals.join("gone-session.resume").exists());
    assert!(journals.join("c-settled.jsonl").exists());
    assert!(!staging.join("old-upload").exists());
    assert!(staging.join("fresh-upload").exists());
    assert!(result.freed_bytes >= 2 * PAYLOAD as u64 + 5_000 + 3_000);

    // The settled session is still there, just without its worktree.
    assert!(core.workspace.chat("c-settled").unwrap().is_some());

    // A paired computer needs `workspace` for both.
    use halterio_remote::Scope;
    use halterio_remote::policy::{Rule, rule};
    assert_eq!(
        rule(methods::GET_STORAGE_USAGE),
        Rule::Remote(Scope::Workspace)
    );
    assert_eq!(
        rule(methods::CLEAN_UP_STORAGE),
        Rule::Remote(Scope::Workspace)
    );

    // Measured again: what's left.
    let after: StorageUsage = serde_json::from_value(
        client
            .call(methods::GET_STORAGE_USAGE, json!({}))
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(after.worktrees.len(), 6);
    assert!(after.cleanup_request().worktrees.is_empty());
    assert_eq!(after.orphan_journals.count, 0);
    assert_eq!(after.upload_staging.count, 0);
}
