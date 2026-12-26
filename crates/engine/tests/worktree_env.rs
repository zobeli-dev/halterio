//! IM17 end to end over the in-memory RPC transport: a project's variables
//! (names only to `GetProjectEnvironment`, the value to this device's
//! `RevealProjectVariable`), `.worktreeinclude` copied into a new worktree
//! with the report the session shows, the variables in a terminal, an Action
//! and an agent run's environment, and the teardown Action before removal:
//! success, failure and the time limit.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use halterio_engine::worktree_env::WorktreeHooks;
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_proto::worktree_env::{IncludeSkipReason, ProjectEnvironmentSnapshot};
use halterio_proto::{
    CreateWorktreeOutcome, HarnessId, ProjectActionDraft, ProjectActionIcon, TerminalEvent,
};
use halterio_rpc::methods;

const SPACE: &str = "space-im17";
const GREETING: &str = "hello from IM17";

async fn git(cwd: &Path, args: &[&str]) {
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
}

fn decoded(events: &[TerminalEvent]) -> String {
    let mut out = Vec::new();
    for event in events {
        if let TerminalEvent::Data { data, .. } = event {
            out.extend(BASE64.decode(data).expect("valid base64"));
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

async fn wait_for_file(path: &Path) -> String {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        if let Ok(text) = std::fs::read_to_string(path)
            && !text.is_empty()
        {
            return text;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{} never appeared",
            path.display()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// A repository with tracked files, ignored local files and a
/// `.worktreeinclude`.
async fn project(dir: &Path, outside: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-b", "main"]).await;
    std::fs::write(dir.join("a.txt"), "tracked\n").unwrap();
    std::fs::write(dir.join("config.json"), "{\"committed\":true}\n").unwrap();
    std::fs::write(dir.join(".env.example"), "EXAMPLE=1\n").unwrap();
    std::fs::write(
        dir.join(".gitignore"),
        ".env\n.env.local\n.env.link\ncerts/\nbig.bin\n",
    )
    .unwrap();
    std::fs::write(
        dir.join(".worktreeinclude"),
        "# local files\n.env*\n!.env.example\ncerts/\nbig.bin\nconfig.json\n",
    )
    .unwrap();
    git(dir, &["add", "."]).await;
    git(dir, &["commit", "-m", "initial"]).await;

    std::fs::write(dir.join(".env"), "DATABASE_URL=postgres://local\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.join(".env"), std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    std::fs::write(dir.join(".env.local"), "LOCAL=1\n").unwrap();
    std::fs::create_dir_all(dir.join("certs")).unwrap();
    std::fs::write(dir.join("certs").join("dev.pem"), "not a real key\n").unwrap();
    std::fs::write(dir.join("notes.txt"), "untracked, not named\n").unwrap();
    // A dirty tracked file: the worktree keeps the committed one.
    std::fs::write(dir.join("config.json"), "{\"committed\":false}\n").unwrap();
    // Over the 10 MB cap, sparse so it costs nothing.
    std::fs::File::create(dir.join("big.bin"))
        .unwrap()
        .set_len(11 * 1024 * 1024)
        .unwrap();
    std::fs::write(outside, "outside the repository\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside, dir.join(".env.link")).unwrap();
}

#[tokio::test]
async fn worktree_environment_end_to_end() {
    let tmp = tempfile::tempdir().unwrap();
    // The only test in this binary: the worktree root comes from the env.
    unsafe { std::env::set_var("HALTERIO_WORKTREES_DIR", tmp.path().join("worktrees")) };
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let core = EngineCore::assemble(
        &data,
        Arc::new(HarnessRegistry::new()),
        HarnessId::Mock,
        None,
    )
    .expect("engine assembles");
    let client = halterio_rpc::memory_client(core.rpc_service());

    let repo = tmp.path().join("demo");
    project(&repo, &tmp.path().join("outside.txt")).await;
    let repo_path = repo.to_string_lossy().to_string();
    core.workspace
        .create_space(SPACE, &core.device_id, &repo_path, None, true)
        .expect("space");

    // ── Variables: names out, values only to Reveal ──────────────────────
    let reply = client
        .call(
            methods::SET_PROJECT_VARIABLES,
            serde_json::json!({
                "spaceId": SPACE,
                "set": [{"name": "IM17_GREETING", "value": GREETING}, {"name": "GONE", "value": "x"}],
                "remove": [],
            }),
        )
        .await
        .expect("SetProjectVariables");
    assert!(
        !reply.to_string().contains(GREETING),
        "a value came back: {reply}"
    );
    let reply = client
        .call(
            methods::SET_PROJECT_VARIABLES,
            serde_json::json!({"spaceId": SPACE, "remove": ["GONE"]}),
        )
        .await
        .expect("remove a variable");
    let snapshot: ProjectEnvironmentSnapshot = serde_json::from_value(reply).unwrap();
    assert_eq!(snapshot.variables, vec!["IM17_GREETING"]);
    assert!(snapshot.worktree_include);
    let got = client
        .call(
            methods::GET_PROJECT_ENVIRONMENT,
            serde_json::json!({"spaceId": SPACE}),
        )
        .await
        .expect("GetProjectEnvironment");
    assert!(!got.to_string().contains(GREETING));
    let revealed = client
        .call(
            methods::REVEAL_PROJECT_VARIABLE,
            serde_json::json!({"spaceId": SPACE, "name": "IM17_GREETING"}),
        )
        .await
        .expect("RevealProjectVariable");
    assert_eq!(revealed["value"], GREETING);
    // Security review 2026-11-26, A-04: a value never crosses the relay,
    // and no other device reveals one, whatever service it reaches.
    let reveal = serde_json::json!({"spaceId": SPACE, "name": "IM17_GREETING"});
    let relay = halterio_rpc::memory_client(core.relay_service());
    let refused = relay
        .call(methods::REVEAL_PROJECT_VARIABLE, reveal.clone())
        .await
        .expect_err("Reveal over the relay");
    assert!(!refused.to_string().contains(GREETING));
    for caller in [
        halterio_rpc::Caller::Peer,
        halterio_rpc::Caller::DirectLink {
            device_id: "phone".into(),
        },
    ] {
        let refused = halterio_rpc::with_caller(
            caller,
            client.call(methods::REVEAL_PROJECT_VARIABLE, reveal.clone()),
        )
        .await
        .expect_err("Reveal from another device");
        assert!(!refused.to_string().contains(GREETING), "{refused}");
    }
    let refused = client
        .call(
            methods::SET_PROJECT_VARIABLES,
            serde_json::json!({"spaceId": SPACE, "set": [{"name": "PATH", "value": "/x"}]}),
        )
        .await
        .expect_err("PATH is Halterio's");
    assert!(refused.to_string().contains("PATH"));

    // A paired device: names with Workspace, setting with Admin, never a
    // value.
    use halterio_remote::Scope;
    use halterio_remote::policy::{Rule, rule};
    assert_eq!(rule(methods::REVEAL_PROJECT_VARIABLE), Rule::LocalOnly);
    assert_eq!(
        rule(methods::GET_PROJECT_ENVIRONMENT),
        Rule::Remote(Scope::Workspace)
    );
    assert_eq!(
        rule(methods::SET_PROJECT_VARIABLES),
        Rule::Remote(Scope::Admin)
    );

    // ── The teardown Action ──────────────────────────────────────────────
    let teardown = |command: &str| ProjectActionDraft {
        name: "Teardown".into(),
        command: command.into(),
        icon: ProjectActionIcon::Configure,
        run_on_worktree_create: false,
        run_on_worktree_remove: true,
    };
    core.project_actions
        .upsert(
            SPACE,
            &repo,
            None,
            teardown(
                "printf '%s|%s' \"$IM17_GREETING\" \"$PWD\" > \"$HALTERIO_PROJECT_ROOT/teardown-ran.txt\"",
            ),
        )
        .expect("save the teardown Action");

    // ── .worktreeinclude ─────────────────────────────────────────────────
    let outcome: CreateWorktreeOutcome = client
        .call_as(
            methods::CREATE_WORKTREE,
            serde_json::json!({"repoPath": repo_path, "branch": "main", "spaceId": SPACE}),
        )
        .await
        .expect("CreateWorktree");
    let worktree = PathBuf::from(&outcome.worktree.path);
    let report = outcome.worktree_include.expect("an include report");
    assert_eq!(
        report.copied,
        vec![".env", ".env.local", "certs/dev.pem"],
        "{report:?}"
    );
    assert_eq!(report.copied_count, 3);
    let skips: Vec<(&str, IncludeSkipReason)> = report
        .skipped
        .iter()
        .map(|s| (s.path.as_str(), s.reason))
        .collect();
    assert!(
        skips.contains(&("big.bin", IncludeSkipReason::TooLarge)),
        "{skips:?}"
    );
    #[cfg(unix)]
    assert!(
        skips.contains(&(".env.link", IncludeSkipReason::Symlink)),
        "{skips:?}"
    );
    assert!(
        report
            .note()
            .unwrap()
            .starts_with("Copied .env, .env.local and certs/dev.pem")
    );
    assert_eq!(
        std::fs::read_to_string(worktree.join(".env")).unwrap(),
        "DATABASE_URL=postgres://local\n"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(worktree.join(".env"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "the copy keeps the file's mode");
        assert!(!worktree.join(".env.link").exists());
    }
    // Tracked files come from the branch, never from the checkout.
    assert_eq!(
        std::fs::read_to_string(worktree.join("config.json")).unwrap(),
        "{\"committed\":true}\n"
    );
    assert!(!worktree.join("notes.txt").exists());
    assert!(!worktree.join("big.bin").exists());

    // ── The variable in a terminal, an Action and an agent run ───────────
    let terminal = core
        .terminals
        .open_with_shell(&worktree.to_string_lossy(), 80, 24, Some("/bin/sh"))
        .expect("terminal");
    let mut rx = core
        .terminals
        .subscribe(&terminal.id, None)
        .expect("subscribe");
    core.terminals
        .write(&terminal.id, "echo \"got:$IM17_GREETING\"\n")
        .expect("write");
    let mut events = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while !decoded(&events).contains(&format!("got:{GREETING}")) {
        let event = tokio::time::timeout_at(deadline, rx.recv())
            .await
            .expect("terminal output in time")
            .expect("terminal alive");
        events.push(event);
    }
    core.terminals.close(&terminal.id).ok();

    let action = core
        .project_actions
        .upsert(
            SPACE,
            &repo,
            None,
            ProjectActionDraft {
                name: "Print".into(),
                command: "printf '%s' \"$IM17_GREETING\" > action-env.txt".into(),
                icon: ProjectActionIcon::Play,
                run_on_worktree_create: false,
                run_on_worktree_remove: false,
            },
        )
        .expect("save an Action")
        .actions
        .into_iter()
        .find(|a| a.name == "Print")
        .unwrap();
    let run = halterio_engine::project_actions::launch_project_action(
        &core.terminals,
        &action,
        &repo,
        &worktree,
        80,
        24,
    )
    .expect("run the Action");
    assert_eq!(
        wait_for_file(&worktree.join("action-env.txt")).await,
        GREETING
    );
    core.terminals.close(&run.terminal.id).ok();

    let mut request: halterio_proto::RunRequest = serde_json::from_value(serde_json::json!({
        "prompt": "p", "model": null, "reasoning": null,
        "cwd": worktree.join("action-env.txt").parent().unwrap(),
        "sandbox": "workspace-write", "resume": null,
    }))
    .unwrap();
    core.registry
        .prepare_run(HarnessId::ClaudeCode, &mut request)
        .await
        .unwrap();
    assert_eq!(
        request.env.get("IM17_GREETING").map(String::as_str),
        Some(GREETING)
    );
    assert!(!format!("{request:?}").contains(GREETING));

    // ── Removal runs the teardown Action first ───────────────────────────
    let deleted = client
        .call(
            methods::DELETE_WORKTREE,
            serde_json::json!({"repoPath": repo_path, "worktreePath": outcome.worktree.path}),
        )
        .await
        .expect("DeleteWorktree");
    assert_eq!(deleted["teardown"]["ok"], true, "{deleted}");
    assert!(!worktree.exists());
    let ran = std::fs::read_to_string(repo.join("teardown-ran.txt")).unwrap();
    let canonical = std::fs::canonicalize(tmp.path()).unwrap();
    assert!(
        ran.starts_with(&format!("{GREETING}|{}", canonical.display())),
        "{ran}"
    );

    // A failure is reported; the worktree goes anyway.
    core.project_actions
        .upsert(
            SPACE,
            &repo,
            Some("teardown"),
            teardown("echo boom; exit 3"),
        )
        .expect("update the teardown Action");
    let made = core.repos.create_worktree(&repo, "main").await.unwrap();
    let report = core
        .repos
        .delete_worktree_reporting(&repo, Path::new(&made.path))
        .await
        .unwrap()
        .expect("a teardown report");
    assert!(!report.ok);
    assert_eq!(report.exit_code, Some(3));
    assert!(report.output.contains("boom"));
    assert!(!Path::new(&made.path).exists());

    // So is a timeout, and the Action and what it started are stopped.
    core.project_actions
        .upsert(
            SPACE,
            &repo,
            Some("teardown"),
            teardown("sleep 30 & sleep 30"),
        )
        .expect("update the teardown Action");
    core.worktree_env
        .set_teardown_timeout(Duration::from_secs(1));
    let made = core.repos.create_worktree(&repo, "main").await.unwrap();
    let started = std::time::Instant::now();
    let report = core
        .repos
        .delete_worktree_reporting(&repo, Path::new(&made.path))
        .await
        .unwrap()
        .expect("a teardown report");
    assert!(report.timed_out && !report.ok, "{report:?}");
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(!Path::new(&made.path).exists());

    // Never for the project's own checkout.
    assert!(core.worktree_env.removing(&repo, &repo).await.is_none());
}
