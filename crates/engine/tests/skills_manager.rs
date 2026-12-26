//! IM37 over a real engine's RPC: preview a skill from a Git repository,
//! install it into `~/.agents/skills` (a temporary HOME), see it listed for
//! every agent, and remove it. Hooks the person's own Git configuration
//! names don't run during the fetch, and the account relay refuses every
//! change. The rules themselves are tested in `skills_manager/tests.rs`.
//!
//! One test: it sets HOME and GIT_CONFIG_GLOBAL for the whole process.

use std::path::Path;
use std::sync::Arc;

use halterio_engine::skills_manager::{AGENTS, PreviewStatus, SkillPreview, SkillsSnapshot};
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_proto::HarnessId;
use halterio_rpc::methods;
use serde_json::json;

fn git(cwd: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_skill_from_git_installs_for_every_agent_and_nothing_runs() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();

    // A repository with a skill and a file that would be a hook if Git ran
    // anything from the checkout.
    let work = temp.path().join("work");
    std::fs::create_dir_all(work.join("skills/review")).unwrap();
    std::fs::write(
        work.join("skills/review/SKILL.md"),
        "---\nname: review\ndescription: Review a diff\n---\nRead the diff first.\n",
    )
    .unwrap();
    std::fs::write(work.join("post-checkout"), "#!/bin/sh\ntouch \"$HOME/hook-ran\"\n").unwrap();
    git(&work, &["init", "-q"]);
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-q", "-m", "skills"]);
    let bare = temp.path().join("skills.git");
    git(
        temp.path(),
        &["clone", "-q", "--bare", work.to_str().unwrap(), bare.to_str().unwrap()],
    );

    // The person's own Git configuration names a hooks folder and a
    // template whose hooks would run on checkout.
    let marker = temp.path().join("global-hook-ran");
    let hooks = temp.path().join("global-hooks");
    let template = temp.path().join("template/hooks");
    for dir in [&hooks, &template] {
        std::fs::create_dir_all(dir).unwrap();
        let hook = dir.join("post-checkout");
        std::fs::write(&hook, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let config = temp.path().join("gitconfig");
    std::fs::write(
        &config,
        format!(
            "[core]\n\thooksPath = {}\n[init]\n\ttemplateDir = {}\n",
            hooks.display(),
            template.parent().unwrap().display()
        ),
    )
    .unwrap();
    // SAFETY: this file's only test sets them before the engine starts.
    unsafe {
        std::env::set_var("HOME", &home);
        std::env::set_var("USERPROFILE", &home);
        std::env::set_var("GIT_CONFIG_GLOBAL", &config);
    }
    // The configuration does run hooks for a plain clone, so the check
    // below means something.
    let plain = temp.path().join("plain");
    git(
        temp.path(),
        &["clone", "-q", bare.to_str().unwrap(), plain.to_str().unwrap()],
    );
    assert!(marker.exists(), "the global hook runs for an ordinary clone");
    std::fs::remove_file(&marker).unwrap();

    let core = EngineCore::assemble(
        &temp.path().join("data"),
        Arc::new(HarnessRegistry::new()),
        HarnessId::Mock,
        None,
    )
    .expect("engine core assembles");
    let client = halterio_rpc::memory_client(core.rpc_service());
    let source = json!({
        "kind": "git",
        "url": format!("file://{}", bare.display()),
        "subfolder": "skills/review",
    });

    let preview: SkillPreview = serde_json::from_value(
        client
            .call(methods::PREVIEW_SKILL, json!({ "source": source }))
            .await
            .expect("preview"),
    )
    .unwrap();
    assert_eq!(preview.name, "review");
    assert!(preview.text.contains("Read the diff first."));
    assert_eq!(preview.status, PreviewStatus::New);
    assert!(!marker.exists(), "no hook ran for the preview");

    // The account relay refuses the change before it reaches the engine.
    let relay = halterio_rpc::memory_client(core.relay_service());
    let refused = relay
        .call(
            methods::INSTALL_SKILL,
            json!({ "source": source, "expectedCommit": preview.commit }),
        )
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("Direct Link"), "{refused}");
    assert!(!home.join(".agents/skills/review").exists());
    // Listing is fine there.
    relay
        .call(methods::LIST_GLOBAL_SKILLS, json!({}))
        .await
        .expect("list over the relay");

    let snapshot: SkillsSnapshot = serde_json::from_value(
        client
            .call(
                methods::INSTALL_SKILL,
                json!({ "source": source, "expectedCommit": preview.commit }),
            )
            .await
            .expect("install"),
    )
    .unwrap();
    assert!(!marker.exists(), "no hook ran for the install");
    assert!(!home.join("hook-ran").exists());
    assert!(home.join(".agents/skills/review/SKILL.md").is_file());
    assert_eq!(
        Path::new(&snapshot.install_root),
        home.join(".agents/skills").as_path()
    );
    let review = snapshot
        .skills
        .iter()
        .find(|skill| skill.name == "review")
        .expect("listed");
    assert_eq!(review.agents, AGENTS);
    assert_eq!(review.managed.as_ref().unwrap().commit, preview.commit);

    let listed: SkillsSnapshot = serde_json::from_value(
        client
            .call(methods::LIST_GLOBAL_SKILLS, json!({}))
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(listed, snapshot);

    let error = client
        .call(methods::REMOVE_SKILL, json!({ "name": "../home" }))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("folder name"), "{error}");
    let removed: SkillsSnapshot = serde_json::from_value(
        client
            .call(methods::REMOVE_SKILL, json!({ "name": "review" }))
            .await
            .expect("remove"),
    )
    .unwrap();
    assert!(removed.skills.iter().all(|skill| skill.name != "review"));
    assert!(!home.join(".agents/skills/review").exists());
}
