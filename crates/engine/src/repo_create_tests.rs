use std::collections::VecDeque;
#[cfg(not(windows))]
use std::fs::canonicalize;
use std::sync::Mutex;

// Compare the ordinary path the folder browser and Git use on Windows.
#[cfg(windows)]
use dunce::canonicalize;

use super::*;

/// `gh` answering from a script, recording every call.
#[derive(Default)]
struct ScriptedGh {
    answers: Mutex<VecDeque<GhRun>>,
    calls: Mutex<Vec<(Vec<String>, Option<PathBuf>)>>,
}

impl ScriptedGh {
    fn answering(answers: impl IntoIterator<Item = GhRun>) -> Self {
        Self {
            answers: Mutex::new(answers.into_iter().collect()),
            calls: Mutex::default(),
        }
    }

    fn calls(&self) -> Vec<(Vec<String>, Option<PathBuf>)> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl GhRunner for ScriptedGh {
    async fn run(&self, args: &[&str], cwd: Option<&Path>, _: Duration) -> GhRun {
        self.calls.lock().unwrap().push((
            args.iter().map(|arg| arg.to_string()).collect(),
            cwd.map(Path::to_path_buf),
        ));
        self.answers
            .lock()
            .unwrap()
            .pop_front()
            .expect("an unscripted gh call")
    }
}

fn exited(success: bool, stdout: &str, stderr: &str) -> GhRun {
    GhRun::Exited {
        success,
        stdout: stdout.into(),
        stderr: stderr.into(),
    }
}

fn repos(data: &Path) -> Repos {
    Repos::with_worktrees_root(data, "device-test", data.join("worktrees"))
}

#[test]
fn names_stay_one_folder_inside_the_parent() {
    assert_eq!(folder_name("weather app").as_deref(), Some("weather-app"));
    assert_eq!(folder_name("  demo repo! ").as_deref(), Some("demo-repo-"));
    // Separators and traversal can't leave the parent.
    assert_eq!(folder_name("../etc").as_deref(), Some("..-etc"));
    assert_eq!(folder_name("a/b\\c").as_deref(), Some("a-b-c"));
    assert_eq!(folder_name(".."), None);
    assert_eq!(folder_name("."), None);
    assert_eq!(folder_name("/"), None);
    assert_eq!(folder_name(""), None);
    assert_eq!(folder_name("---"), None);
    // A leading dash would read as an option to gh.
    assert_eq!(folder_name("--public").as_deref(), Some("public"));
    assert_eq!(folder_name("-x").as_deref(), Some("x"));
    // GitHub's own length limit.
    assert_eq!(folder_name(&"a".repeat(100)).map(|n| n.len()), Some(100));
    assert_eq!(folder_name(&"a".repeat(101)), None);
}

#[test]
fn the_parent_must_be_an_existing_absolute_folder() {
    let temp = tempfile::tempdir().unwrap();
    assert!(parent_folder("relative/dir").is_err());
    assert!(parent_folder(&temp.path().join("missing").to_string_lossy()).is_err());
    let file = temp.path().join("file");
    std::fs::write(&file, "x").unwrap();
    assert!(parent_folder(&file.to_string_lossy()).is_err());
    let resolved = parent_folder(&temp.path().to_string_lossy()).unwrap();
    assert_eq!(resolved, canonicalize(temp.path()).unwrap());
}

#[tokio::test]
async fn creates_in_the_browsed_folder_without_github() {
    let temp = tempfile::tempdir().unwrap();
    let repos = repos(&temp.path().join("data"));
    let parent = temp.path().join("Code");
    std::fs::create_dir_all(&parent).unwrap();
    let gh = ScriptedGh::default();

    let created = create(
        &repos,
        &gh,
        "weather app",
        Some(&parent.to_string_lossy()),
        None,
    )
    .await
    .expect("created");

    let target = canonicalize(&parent).unwrap().join("weather-app");
    assert_eq!(PathBuf::from(&created.repo.path), target);
    assert_eq!(created.repo.name, "weather-app");
    assert_eq!(created.repo.default_branch.as_deref(), Some("main"));
    assert!(target.join(".git").is_dir());
    // No commit, no template: only `.git`.
    let entries: Vec<_> = std::fs::read_dir(&target).unwrap().collect();
    assert_eq!(entries.len(), 1);
    assert_eq!(created.github, None);
    assert!(gh.calls().is_empty(), "no gh without the box ticked");
    // Remembered like any other repository.
    assert_eq!(repos.list().await.len(), 1);
}

#[tokio::test]
async fn an_existing_folder_is_never_taken_over() {
    let temp = tempfile::tempdir().unwrap();
    let repos = repos(&temp.path().join("data"));
    let parent = temp.path().join("Code");
    std::fs::create_dir_all(parent.join("app")).unwrap();
    std::fs::write(parent.join("app").join("keep.txt"), "mine").unwrap();
    let gh = ScriptedGh::default();

    let error = create(&repos, &gh, "app", Some(&parent.to_string_lossy()), None)
        .await
        .expect_err("existing folder refused");
    assert!(error.to_string().contains("already in"), "{error}");
    assert!(!parent.join("app").join(".git").exists());
    assert_eq!(
        std::fs::read_to_string(parent.join("app").join("keep.txt")).unwrap(),
        "mine"
    );
    // A file of that name too.
    std::fs::write(parent.join("notes"), "x").unwrap();
    assert!(
        create(&repos, &gh, "notes", Some(&parent.to_string_lossy()), None)
            .await
            .is_err()
    );
    // Traversal names never escape the parent.
    let error = create(&repos, &gh, "..", Some(&parent.to_string_lossy()), None)
        .await
        .expect_err("dot-dot refused");
    assert!(error.to_string().contains("folder name"), "{error}");
    assert!(gh.calls().is_empty());
}

#[tokio::test]
async fn the_default_parent_stays_the_data_dir_repos() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("data");
    let repos = repos(&data);
    let created = create(&repos, &ScriptedGh::default(), "demo", None, None)
        .await
        .unwrap();
    assert_eq!(
        PathBuf::from(&created.repo.path),
        data.join("repos").join("demo")
    );
}

#[tokio::test]
async fn github_runs_gh_repo_create_private_in_the_new_folder() {
    let temp = tempfile::tempdir().unwrap();
    let repos = repos(&temp.path().join("data"));
    let parent = temp.path().join("Code");
    std::fs::create_dir_all(&parent).unwrap();
    let gh = ScriptedGh::answering([exited(
        true,
        "https://github.com/octo/weather-app\n",
        "✓ Added remote https://github.com/octo/weather-app.git\n",
    )]);

    let created = create(
        &repos,
        &gh,
        "weather app",
        Some(&parent.to_string_lossy()),
        Some(NewProjectGithub::default()),
    )
    .await
    .unwrap();

    let target = canonicalize(&parent).unwrap().join("weather-app");
    let calls = gh.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].0,
        [
            "repo",
            "create",
            "--private",
            "--source",
            ".",
            "--remote",
            "origin",
            "--",
            "weather-app"
        ]
    );
    assert_eq!(calls[0].1.as_deref(), Some(target.as_path()));
    assert_eq!(
        created.github,
        Some(NewProjectGithubOutcome {
            url: Some("https://github.com/octo/weather-app".into()),
            error: None,
        })
    );
}

#[tokio::test]
async fn public_only_when_asked_for() {
    let temp = tempfile::tempdir().unwrap();
    let gh = ScriptedGh::answering([exited(true, "https://github.com/octo/site\n", "")]);
    create_on_github(&gh, temp.path(), "site", false).await;
    assert_eq!(gh.calls()[0].0[2], "--public");
}

#[tokio::test]
async fn a_github_failure_keeps_the_local_project() {
    let temp = tempfile::tempdir().unwrap();
    let repos = repos(&temp.path().join("data"));
    let parent = temp.path().join("Code");
    std::fs::create_dir_all(&parent).unwrap();
    let gh = ScriptedGh::answering([exited(
        false,
        "",
        "GraphQL: Name already exists on this account (createRepository)\n",
    )]);

    let created = create(
        &repos,
        &gh,
        "app",
        Some(&parent.to_string_lossy()),
        Some(NewProjectGithub::default()),
    )
    .await
    .expect("the local half succeeded");

    assert!(PathBuf::from(&created.repo.path).join(".git").is_dir());
    let outcome = created.github.expect("an outcome");
    assert_eq!(outcome.url, None);
    assert_eq!(
        outcome.error.as_deref(),
        Some("You already have a GitHub repository named app.")
    );
    assert_eq!(repos.list().await.len(), 1);
}

#[tokio::test]
async fn gh_failures_read_as_sentences() {
    let temp = tempfile::tempdir().unwrap();
    let error = |run: GhRun| async {
        create_on_github(&ScriptedGh::answering([run]), temp.path(), "app", true)
            .await
            .error
            .unwrap()
    };
    assert_eq!(
        error(GhRun::Missing).await,
        "The GitHub CLI (gh) isn’t installed on the computer the project is on."
    );
    assert!(
        error(exited(
            false,
            "",
            "To get started with GitHub CLI, please run:  gh auth login"
        ))
        .await
        .contains("isn’t signed in")
    );
    assert!(error(GhRun::TimedOut).await.contains("too long"));
    assert_eq!(
        error(exited(false, "", "\nHTTP 422: Repository creation failed.\n")).await,
        "gh repo create failed: HTTP 422: Repository creation failed."
    );
}

#[tokio::test]
async fn status_reports_missing_signed_out_and_ready() {
    assert_eq!(
        status(&ScriptedGh::answering([GhRun::Missing])).await,
        GithubCliStatus::Missing
    );
    assert_eq!(
        status(&ScriptedGh::answering([exited(
            false,
            "",
            "You are not logged into any GitHub hosts."
        )]))
        .await,
        GithubCliStatus::SignedOut
    );
    let gh = ScriptedGh::answering([
        exited(true, "", "github.com\n  ✓ Logged in to github.com account octo"),
        exited(true, "octo\n", ""),
    ]);
    let ready = status(&gh).await;
    let calls = gh.calls();
    assert_eq!(calls[0].0, ["auth", "status", "--hostname", "github.com"]);
    if std::env::var_os("GH_TOKEN").is_none() && std::env::var_os("GITHUB_TOKEN").is_none() {
        assert_eq!(
            ready,
            GithubCliStatus::Ready {
                login: Some("octo".into())
            }
        );
        assert_eq!(calls[1].0, ["config", "get", "user", "-h", "github.com"]);
    } else {
        assert_eq!(ready, GithubCliStatus::Ready { login: None });
    }
}

#[tokio::test]
async fn the_relay_refuses_the_github_half_only() {
    struct Echo;
    #[async_trait]
    impl RpcService for Echo {
        async fn handle(&self, method: &str, _: serde_json::Value) -> Result<RpcReply, RpcError> {
            RpcReply::value(&serde_json::json!({ "method": method }))
        }
    }
    let relay = refuse_over_relay(Arc::new(Echo));
    let refused = |result: Result<RpcReply, RpcError>| {
        matches!(result, Err(RpcError::Failed(message)) if message == GITHUB_OVER_RELAY_REFUSAL)
    };
    assert!(refused(
        relay
            .handle(methods::GITHUB_CLI_STATUS, serde_json::json!({}))
            .await
    ));
    assert!(refused(
        relay
            .handle(
                methods::CREATE_REPO,
                serde_json::json!({ "name": "x", "github": { "private": true } }),
            )
            .await
    ));
    assert!(
        relay
            .handle(methods::CREATE_REPO, serde_json::json!({ "name": "x" }))
            .await
            .is_ok()
    );
    assert!(
        relay
            .handle(
                methods::CREATE_REPO,
                serde_json::json!({ "name": "x", "github": null }),
            )
            .await
            .is_ok()
    );
    assert!(
        relay
            .handle(methods::LIST_REPOS, serde_json::json!({}))
            .await
            .is_ok()
    );
}

/// The wrapper is wired into the engine's own relay service (CI runs --lib,
/// not device_routing): what the account relay serves refuses the status
/// check and the GitHub half, and nothing is made on disk.
#[tokio::test]
async fn the_engines_relay_service_refuses_the_github_half() {
    let temp = tempfile::tempdir().unwrap();
    let core = crate::EngineCore::assemble_with_profile(
        crate::EngineProfile::local(temp.path()).unwrap(),
        Arc::new(crate::registry::HarnessRegistry::new()),
        halterio_proto::HarnessId::Codex,
        None,
    )
    .unwrap();
    let relay = core.relay_service();
    let refused = |result: Result<RpcReply, RpcError>| {
        matches!(result, Err(RpcError::Failed(message)) if message == GITHUB_OVER_RELAY_REFUSAL)
    };
    assert!(refused(
        relay
            .handle(methods::GITHUB_CLI_STATUS, serde_json::json!({}))
            .await
    ));
    let parent = temp.path().join("code");
    std::fs::create_dir(&parent).unwrap();
    assert!(refused(
        relay
            .handle(
                methods::CREATE_REPO,
                serde_json::json!({
                    "name": "x",
                    "parent": parent.to_string_lossy(),
                    "github": { "private": true },
                }),
            )
            .await
    ));
    assert!(!parent.join("x").exists(), "nothing was made");
    core.shutdown().await;
}
