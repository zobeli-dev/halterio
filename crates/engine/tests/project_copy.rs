//! Copy a project to another computer (Phase 10 T14), end to end over Direct
//! Link: engine A pairs with engine B, then copies a project of its own
//! (cloned from a local bare repository) into a folder on B, with the
//! ignored files its `.worktreeinclude` names. Also: what blocks a copy
//! (unpushed work, a folder already there), the Direct-Link-only rule for
//! those files, and what an address from another computer may be.
//!
//! The "ssh" here is a shell function.
#![cfg(unix)]

use std::sync::{Arc, Once};
use std::time::Duration;

use halterio_engine::EngineCore;
use halterio_engine::registry::HarnessRegistry;
use halterio_harness::mock::MockHarness;
use halterio_proto::HarnessId;
use halterio_proto::project_copy::{
    DIRECT_LINK_ONLY, NOT_COPYABLE_ORIGIN, ProjectCopyPlan, ProjectCopyResult,
};
use halterio_proto::worktree_env::IncludeSkipReason;
use halterio_rpc::{RpcClient, methods};
use serde_json::{Value, json};
use tokio::sync::mpsc;

const WAIT: Duration = Duration::from_secs(30);

/// How the person's git is set up on both computers: it takes folders and
/// helper programs, always; `ssh://here/<folder>` reads and writes that
/// folder; and `https://folder.example/<folder>` is rewritten to it. It
/// never takes `http`, nor `git` in a folder called `strict`. Every test
/// calls this first.
fn persons_git() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let strict = tempfile::NamedTempFile::new().unwrap().keep().unwrap().1;
        std::fs::write(&strict, "[protocol \"git\"]\n\tallow = never\n").unwrap();
        let settings = [
            ("protocol.file.allow", "always"),
            ("protocol.ext.allow", "always"),
            ("protocol.http.allow", "never"),
            ("includeIf.gitdir:**/strict/.path", strict.to_str().unwrap()),
            ("ssh.variant", "simple"),
            ("core.sshCommand", "f() { eval \"$2\"; }; f"),
            ("url./.insteadOf", "https://folder.example/"),
        ];
        // SAFETY: before any engine or git of this process, and nothing
        // changes the environment afterwards.
        unsafe {
            std::env::set_var("GIT_CONFIG_COUNT", settings.len().to_string());
            for (n, (key, value)) in settings.iter().enumerate() {
                std::env::set_var(format!("GIT_CONFIG_KEY_{n}"), key);
                std::env::set_var(format!("GIT_CONFIG_VALUE_{n}"), value);
            }
        }
    });
}

fn registry() -> Arc<HarnessRegistry> {
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(MockHarness { script: vec![] }));
    Arc::new(registry)
}

async fn assemble(root: &std::path::Path) -> (EngineCore, RpcClient) {
    let core = EngineCore::assemble(&root.join("data"), registry(), HarnessId::Mock, None)
        .expect("engine core assembles");
    core.start_remote_access().await;
    let local = halterio_rpc::memory_client(core.rpc_service());
    (core, local)
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

async fn within<F: std::future::Future>(what: &str, future: F) -> F::Output {
    tokio::time::timeout(WAIT, future)
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
}

async fn wait_for<T>(
    stream: &mut mpsc::Receiver<Value>,
    what: &str,
    mut found: impl FnMut(&Value) -> Option<T>,
) -> T {
    within(what, async {
        loop {
            let item = stream
                .recv()
                .await
                .unwrap_or_else(|| panic!("stream ended waiting for {what}"));
            if let Some(found) = found(&item) {
                return found;
            }
        }
    })
    .await
}

fn git(cwd: &std::path::Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "test@test")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "test@test")
        .output()
        .expect("git spawns");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// `<root>/origin.git` (bare) and `<root>/project`, its clone with a pushed
/// `main`, a `.worktreeinclude`, and ignored files: two `.env`s and one too
/// big to copy.
fn project(root: &std::path::Path) -> std::path::PathBuf {
    let bare = root.join("origin.git");
    std::fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "--bare", "-b", "main"]);
    let project = root.join("project");
    let origin = format!("ssh://here{}", bare.display());
    git(root, &["clone", "--", &origin, "project"]);
    // Over ssh an empty origin doesn't say what its first branch is called.
    git(&project, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    std::fs::write(project.join("README.md"), "hello\n").unwrap();
    std::fs::write(project.join(".gitignore"), ".env*\nbig.bin\n").unwrap();
    std::fs::write(project.join(".worktreeinclude"), ".env*\nbig.bin\n").unwrap();
    git(&project, &["add", "."]);
    git(&project, &["commit", "-m", "initial"]);
    git(&project, &["push", "-u", "origin", "main"]);
    std::fs::write(project.join(".env"), "SECRET=1\n").unwrap();
    std::fs::create_dir_all(project.join("config")).unwrap();
    std::fs::write(project.join("config/.env.local"), "LOCAL=2\n").unwrap();
    std::fs::write(project.join("big.bin"), vec![7u8; 2 * 1024 * 1024]).unwrap();
    project
}

/// A (`controller`) pairs with B (`host`) through `AddRemoteHost` and waits
/// for the live link.
async fn pair(controller: &RpcClient, host: &RpcClient) {
    let status = host
        .call(
            methods::SET_REMOTE_ACCESS,
            json!({ "enabled": true, "bind": "127.0.0.1", "port": free_port() }),
        )
        .await
        .unwrap();
    assert_eq!(status["listening"], true, "{status}");
    let offer = host.call(methods::BEGIN_PAIRING, json!({})).await.unwrap();
    let mut events = controller
        .subscribe(methods::ADD_REMOTE_HOST, json!({ "link": offer["uri"] }))
        .await
        .unwrap();
    let approving = async {
        let mut requests = host
            .subscribe(methods::WATCH_PAIRING_REQUESTS, json!({}))
            .await
            .unwrap();
        let pending = wait_for(&mut requests, "a pairing request", |view| {
            (!view["pending"].is_null()).then(|| view["pending"].clone())
        })
        .await;
        host.call(
            methods::APPROVE_PAIRING,
            json!({
                "requestId": pending["requestId"],
                "scopes": pending["suggestedScopes"],
                "fingerprintConfirmed": pending["confirmFingerprint"],
            }),
        )
        .await
        .unwrap()
    };
    let collecting = async {
        while let Some(event) = events.recv().await {
            if event["event"] != "waiting" {
                return event;
            }
        }
        panic!("pairing stream ended");
    };
    let (paired, _) = within("pairing", async { tokio::join!(collecting, approving) }).await;
    assert_eq!(paired["event"], "paired", "{paired}");
    let mut hosts = controller
        .subscribe(methods::WATCH_REMOTE_HOSTS, json!({}))
        .await
        .unwrap();
    wait_for(&mut hosts, "a live link", |view| {
        (view["hosts"][0]["state"] == "connected").then_some(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_and_its_ignored_files_copy_to_a_paired_computer() {
    persons_git();
    let dirs = tempfile::tempdir().unwrap();
    let project = project(dirs.path());
    let (core_a, a) = assemble(&dirs.path().join("a")).await;
    let (core_b, b) = assemble(&dirs.path().join("b")).await;
    let device_b = core_b.device_id.clone();
    core_a
        .workspace
        .create_space(
            "space-project",
            &core_a.device_id,
            project.to_str().unwrap(),
            None,
            true,
        )
        .unwrap();
    pair(&a, &b).await;

    // The plan: names and sizes, the big file marked.
    let plan: ProjectCopyPlan = serde_json::from_value(
        a.call(
            methods::GET_PROJECT_COPY_PLAN,
            json!({ "spaceId": "space-project" }),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(plan.blocker(), None, "{plan:?}");
    assert_eq!(plan.branch.as_deref(), Some("main"));
    assert!(plan.has_include);
    let listed: Vec<_> = plan
        .files
        .iter()
        .map(|file| (file.path.as_str(), file.skip))
        .collect();
    assert_eq!(
        listed,
        [
            (".env", None),
            ("big.bin", Some(IncludeSkipReason::TooLarge)),
            ("config/.env.local", None),
        ]
    );

    // A copy that asks for files B isn't reached for end to end is refused
    // before anything is cloned.
    let parent_b = dirs.path().join("on-b");
    std::fs::create_dir_all(&parent_b).unwrap();
    let err = a
        .call(
            methods::COPY_PROJECT,
            json!({
                "spaceId": "space-project",
                "targetDeviceId": "device-on-the-relay",
                "parent": parent_b,
                "files": [".env"],
            }),
        )
        .await
        .expect_err("files need Direct Link");
    assert!(err.to_string().contains(DIRECT_LINK_ONLY), "{err}");
    assert!(!parent_b.join("origin").exists());

    // The copy: cloned on B on main, the two .env files there, the big one
    // and a path outside the project not.
    let result: ProjectCopyResult = serde_json::from_value(
        a.call(
            methods::COPY_PROJECT,
            json!({
                "spaceId": "space-project",
                "targetDeviceId": device_b,
                "parent": parent_b,
                "files": [".env", "config/.env.local", "big.bin", "../escape"],
            }),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    let clone = parent_b.join("origin");
    assert_eq!(std::path::Path::new(&result.repo.path), clone);
    assert_eq!(result.repo.default_branch.as_deref(), Some("main"));
    assert_eq!(result.copied, [".env", "config/.env.local"]);
    let skipped: Vec<_> = result
        .skipped
        .iter()
        .map(|skip| (skip.path.as_str(), skip.reason))
        .collect();
    assert_eq!(
        skipped,
        [
            ("big.bin", IncludeSkipReason::TooLarge),
            ("../escape", IncludeSkipReason::Outside),
        ]
    );
    assert_eq!(std::fs::read_to_string(clone.join(".env")).unwrap(), "SECRET=1\n");
    assert_eq!(
        std::fs::read_to_string(clone.join("config/.env.local")).unwrap(),
        "LOCAL=2\n"
    );
    assert!(!clone.join("big.bin").exists());
    // B made the clone (it is B's repository), not A.
    let holds = |repos: Value| {
        repos
            .as_array()
            .is_some_and(|repos| repos.iter().any(|repo| repo["path"] == result.repo.path))
    };
    assert!(holds(b.call(methods::LIST_REPOS, json!({})).await.unwrap()));
    assert!(!holds(a.call(methods::LIST_REPOS, json!({})).await.unwrap()));
    assert_eq!(std::fs::read_to_string(clone.join("README.md")).unwrap(), "hello\n");

    // The same folder again: refused, nothing switched or overwritten.
    let err = a
        .call(
            methods::COPY_PROJECT,
            json!({
                "spaceId": "space-project",
                "targetDeviceId": device_b,
                "parent": parent_b,
                "files": [],
            }),
        )
        .await
        .expect_err("the folder is there");
    assert!(err.to_string().contains("already exists"), "{err}");

    // A Cloud computer has an ordinary device id; the edge's list says so,
    // and a copy to one is refused before anything is cloned.
    core_a.peers.set_cloud_computers([device_b.clone()]);
    let parent_cloud = dirs.path().join("on-cloud");
    std::fs::create_dir_all(&parent_cloud).unwrap();
    let err = a
        .call(
            methods::COPY_PROJECT,
            json!({
                "spaceId": "space-project",
                "targetDeviceId": device_b,
                "parent": parent_cloud,
                "files": [],
            }),
        )
        .await
        .expect_err("not to a Cloud computer");
    assert!(err.to_string().contains("Cloud computer"), "{err}");
    assert_eq!(std::fs::read_dir(&parent_cloud).unwrap().count(), 0);
    core_a.peers.set_cloud_computers(Vec::<String>::new());

    // B never writes outside a fresh clone, or into .git.
    for (repo, file) in [
        (clone.to_str().unwrap(), ".git/hooks/post-checkout"),
        (clone.to_str().unwrap(), ".env"),
        (project.to_str().unwrap(), ".env.extra"),
    ] {
        let err = a
            .call(
                methods::WRITE_PROJECT_COPY_FILE,
                json!({
                    "targetDeviceId": device_b,
                    "repoPath": repo,
                    "file": file,
                    "contentBase64": "eA==",
                }),
            )
            .await
            .expect_err(file);
        assert!(!err.to_string().is_empty());
    }
    assert!(!clone.join(".git/hooks/post-checkout").exists());
    assert!(!project.join(".env.extra").exists());

    // A file the plan doesn't offer is never read.
    let err = a
        .call(
            methods::READ_PROJECT_COPY_FILE,
            json!({ "spaceId": "space-project", "file": "README.md" }),
        )
        .await
        .expect_err("a tracked file isn’t offered");
    assert!(err.to_string().contains("isn’t one of the files"), "{err}");

    // A branch of its own, pushed: the copy is on it.
    git(&project, &["checkout", "-b", "feature"]);
    std::fs::write(project.join("feature.txt"), "f\n").unwrap();
    git(&project, &["add", "feature.txt"]);
    git(&project, &["commit", "-m", "feature"]);
    // Unpushed: refused with the reason.
    let err = a
        .call(
            methods::COPY_PROJECT,
            json!({
                "spaceId": "space-project",
                "targetDeviceId": device_b,
                "parent": dirs.path().join("on-b-2"),
                "files": [],
            }),
        )
        .await
        .expect_err("unpushed work");
    assert!(err.to_string().contains("Push feature first"), "{err}");
    git(&project, &["push", "-u", "origin", "feature"]);
    let parent_2 = dirs.path().join("on-b-2");
    std::fs::create_dir_all(&parent_2).unwrap();
    let result: ProjectCopyResult = serde_json::from_value(
        a.call(
            methods::COPY_PROJECT,
            json!({
                "spaceId": "space-project",
                "targetDeviceId": device_b,
                "parent": parent_2,
                "files": [],
            }),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(result.repo.default_branch.as_deref(), Some("feature"));
    assert_eq!(
        git(&parent_2.join("origin"), &["branch", "--show-current"]),
        "feature"
    );
    assert!(parent_2.join("origin/feature.txt").exists());
    assert!(!parent_2.join("origin/.env").exists(), "files are opt-in");

    // Commits on another origin branch only (pushed as `review`): origin's
    // `feature` lacks them, so the copy is refused.
    std::fs::write(project.join("more.txt"), "m\n").unwrap();
    git(&project, &["add", "more.txt"]);
    git(&project, &["commit", "-m", "more"]);
    git(&project, &["push", "origin", "HEAD:review"]);
    let parent_3 = dirs.path().join("on-b-3");
    std::fs::create_dir_all(&parent_3).unwrap();
    let copy_to_3 = || {
        a.call(
            methods::COPY_PROJECT,
            json!({
                "spaceId": "space-project",
                "targetDeviceId": device_b,
                "parent": parent_3,
                "files": [],
            }),
        )
    };
    let err = copy_to_3().await.expect_err("origin/feature lacks a commit");
    assert!(err.to_string().contains("1 commit isn’t"), "{err}");

    // The branch deleted on origin while this checkout still has a stale
    // `origin/feature`: the clone fails as a whole and leaves no folder, so
    // a retry after pushing again isn't refused as "already exists".
    git(&project, &["push", "origin", "HEAD:feature"]);
    let bare = dirs.path().join("origin.git");
    git(&bare, &["branch", "-D", "feature"]);
    let err = copy_to_3().await.expect_err("feature is gone from origin");
    assert!(!err.to_string().contains("already exists"), "{err}");
    assert!(!parent_3.join("origin").exists(), "no half-made clone");
    git(&project, &["push", "origin", "HEAD:feature"]);
    let result: ProjectCopyResult =
        serde_json::from_value(copy_to_3().await.unwrap()).unwrap();
    assert_eq!(result.repo.default_branch.as_deref(), Some("feature"));
    assert!(parent_3.join("origin/more.txt").exists());

    // A detached HEAD on a commit no origin branch holds: refused.
    git(&project, &["checkout", "--detach"]);
    std::fs::write(project.join("detached.txt"), "d\n").unwrap();
    git(&project, &["add", "detached.txt"]);
    git(&project, &["commit", "-m", "detached"]);
    let parent_4 = dirs.path().join("on-b-4");
    std::fs::create_dir_all(&parent_4).unwrap();
    let err = a
        .call(
            methods::COPY_PROJECT,
            json!({
                "spaceId": "space-project",
                "targetDeviceId": device_b,
                "parent": parent_4,
                "files": [],
            }),
        )
        .await
        .expect_err("a detached commit isn’t on origin");
    assert!(err.to_string().contains("isn’t on origin"), "{err}");
    assert_eq!(std::fs::read_dir(&parent_4).unwrap().count(), 0);

    core_a.shutdown().await;
    core_b.shutdown().await;
}

/// Whatever the person's git takes, an address from another computer names
/// a repository on a Git server: for a project copy, and for a clone another
/// device asks for. The person's own clones take any address.
#[tokio::test(flavor = "multi_thread")]
async fn an_address_from_another_computer_is_no_folder_or_command() {
    persons_git();
    let dirs = tempfile::tempdir().unwrap();
    let root = dirs.path();
    let project = project(root);
    let bare = root.join("origin.git").display().to_string();
    let ran = root.join("ran");
    let command = format!("ext::sh -c touch% {}", ran.display());
    let _ = std::process::Command::new("git")
        .args(["ls-remote", &command])
        .output()
        .unwrap();
    assert!(ran.exists(), "the person's own git would");
    std::fs::remove_file(&ran).unwrap();

    let (core_a, a) = assemble(&root.join("a")).await;
    let (core_b, b) = assemble(&root.join("b")).await;
    let device_b = core_b.device_id.clone();
    pair(&a, &b).await;
    let parent = root.join("on-b");
    std::fs::create_dir_all(&parent).unwrap();
    let untouched = |what: &str| {
        assert!(!ran.exists(), "{what} ran a command");
        assert_eq!(std::fs::read_dir(&parent).unwrap().count(), 0, "{what}");
    };

    let refused = "can only name a repository on a Git server";
    let cases = [
        (command, refused),
        (format!("file://{bare}"), refused),
        (bare.clone(), refused),
        // Git's own refusal: only the person's settings make it a folder.
        (format!("https://folder.example{bare}"), "not allowed"),
    ];
    for (url, why) in &cases {
        let copy = json!({ "url": url, "parent": parent, "branch": "main" });
        let err = b.call(methods::CLONE_PROJECT_COPY, copy).await;
        let err = err.expect_err(url).to_string();
        assert!(err.contains(why), "{url}: {err}");
        untouched(url);
        for (method, params) in [
            (methods::CLONE_PROJECT_COPY, json!({ "parent": parent })),
            (methods::CLONE_REPO, json!({ "parent": parent })),
            (methods::CLONE_REPO, json!({ "ownerFallback": true })),
            (methods::CLONE_REPO, json!({})),
        ] {
            let mut asked = params.clone();
            asked["url"] = json!(url);
            asked["targetDeviceId"] = json!(device_b);
            let err = a.call(method, asked).await.expect_err(url).to_string();
            assert!(err.contains(why), "{method} {params} {url}: {err}");
            untouched(url);
        }
    }
    let repos = b.call(methods::LIST_REPOS, json!({})).await.unwrap();
    assert_eq!(repos, json!([]), "nothing was cloned or added");

    // A project whose origin is a folder: said before anything is cloned.
    git(&project, &["remote", "set-url", "origin", &bare]);
    let workspace = &core_a.workspace;
    let path = project.to_str().unwrap();
    workspace
        .create_space("space-project", &core_a.device_id, path, None, true)
        .unwrap();
    let copy = json!({
        "spaceId": "space-project", "targetDeviceId": device_b, "parent": parent, "files": [],
    });
    let err = a.call(methods::COPY_PROJECT, copy).await;
    let err = err.expect_err("a folder origin").to_string();
    assert!(err.contains(NOT_COPYABLE_ORIGIN), "{err}");
    untouched("the copy");

    // What the person's git never takes isn't taken from another computer
    // either, also where that is so in one folder only. Nothing listens there.
    let strict = root.join("strict");
    std::fs::create_dir_all(&strict).unwrap();
    for (scheme, parent, why) in [
        ("http", &parent, "'http' not allowed"),
        ("git", &strict, "'git' not allowed"),
        ("git", &parent, "unable to connect"),
    ] {
        let url = format!("{scheme}://127.0.0.1:{}/app", free_port());
        for method in [methods::CLONE_PROJECT_COPY, methods::CLONE_REPO] {
            let asked = json!({ "url": url, "parent": parent, "targetDeviceId": device_b });
            let err = a.call(method, asked).await.expect_err(&url).to_string();
            assert!(err.contains(why), "{method} {url}: {err}");
            assert_eq!(std::fs::read_dir(parent).unwrap().count(), 0, "{url}");
        }
    }

    // An address on a server is cloned for another device, however its scheme
    // is typed, and the person clones a folder of their own.
    let server = format!("Ssh://here{bare}");
    let asked = json!({ "url": server, "targetDeviceId": device_b });
    a.call(methods::CLONE_REPO, asked).await.unwrap();
    let own = json!({ "url": bare, "parent": parent });
    b.call(methods::CLONE_REPO, own).await.unwrap();
    assert!(parent.join("origin/README.md").exists());

    core_a.shutdown().await;
    core_b.shutdown().await;
}
