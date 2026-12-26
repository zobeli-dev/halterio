use super::*;

fn write(root: &Path, relative: &str, body: &str) -> PathBuf {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, body).unwrap();
    path
}

fn skill_md(name: &str) -> String {
    format!("---\nname: {name}\ndescription: Reviews {name} things\n---\nRead the diff, then comment.\n")
}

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
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A bare repository at `<dir>/skills.git` from the files in `work`, and
/// its `file://` address.
fn bare_repo(dir: &Path, work: &Path) -> String {
    git(work, &["init", "-q"]);
    git(work, &["add", "-A"]);
    git(work, &["commit", "-q", "-m", "skills"]);
    let bare = dir.join("skills.git");
    git(
        dir,
        &["clone", "-q", "--bare", work.to_str().unwrap(), bare.to_str().unwrap()],
    );
    format!("file://{}", bare.display())
}

fn head(repo: &Path) -> String {
    let output = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(repo)
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn folder(path: &Path) -> SkillSource {
    SkillSource::Folder {
        path: path.to_string_lossy().into_owned(),
    }
}

#[tokio::test]
async fn a_folder_installs_for_every_agent_without_links_or_git() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let source = temp.path().join("src/review");
    write(&source, "SKILL.md", &skill_md("review"));
    let script = write(&source, "scripts/check.sh", "#!/bin/sh\necho hi\n");
    write(&source, "notes/deep/a.md", "A");
    write(&source, ".git/config", "[core]");
    write(&source, MARKER, "{\"forged\":true}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o4775)).unwrap();
        let secret = write(temp.path(), "secret.txt", "private");
        std::os::unix::fs::symlink(&secret, source.join("leak.txt")).unwrap();
    }
    let _ = script;

    let preview = preview(&home, &folder(&source)).await.unwrap();
    assert_eq!(preview.name, "review");
    assert_eq!(preview.description, "Reviews review things");
    assert!(preview.text.contains("Read the diff"));
    assert_eq!(preview.status, PreviewStatus::New);
    assert_eq!(preview.files, 3, "SKILL.md, the script and the note");
    assert_eq!(preview.scripts, ["scripts/check.sh"]);
    assert_eq!(preview.skipped, if cfg!(unix) { 1 } else { 0 });
    assert!(preview.commit.is_none());
    assert!(!install_root(&home).exists(), "a preview installs nothing");

    let snapshot = install(&home, &folder(&source), None).await.unwrap();
    let installed = install_root(&home).join("review");
    assert!(installed.join("SKILL.md").is_file());
    assert!(installed.join("notes/deep/a.md").is_file());
    assert!(!installed.join(".git").exists());
    assert!(!installed.join("leak.txt").exists());
    let marker = read_marker(&installed).expect("Halterio's own marker");
    assert_eq!(marker.source, folder(&source));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(installed.join("scripts/check.sh"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o7777, 0o755, "executable, never setuid");
        let mode = std::fs::metadata(installed.join("SKILL.md"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o7777, 0o644);
    }
    let skill = snapshot
        .skills
        .iter()
        .find(|skill| skill.name == "review")
        .expect("listed");
    assert_eq!(skill.agents, AGENTS, "every agent sees it");
    assert!(skill.managed.is_some());
    assert_eq!(Path::new(&skill.dir), installed.as_path());
    // Nothing is left in the staging folder.
    let staging = home.join(".agents").join(STAGING_DIR);
    assert_eq!(std::fs::read_dir(staging).unwrap().count(), 0);
}

#[test]
fn every_agent_discovers_an_installed_skill() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    write(
        &install_root(home),
        "portable/SKILL.md",
        &skill_md("portable"),
    );
    for agent in AGENTS {
        let skills = halterio_harness::discover_global(agent, home).unwrap();
        assert!(
            skills.iter().any(|skill| skill.name == "portable"),
            "{agent:?}"
        );
    }
}

#[tokio::test]
async fn a_git_repository_installs_a_subfolder_at_the_previewed_commit_and_updates() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let work = temp.path().join("work");
    write(&work, "skills/lint/SKILL.md", &skill_md("lint"));
    write(&work, "README.md", "Not a skill");
    #[cfg(unix)]
    std::os::unix::fs::symlink("/etc/passwd", work.join("skills/lint/passwd")).unwrap();
    let url = bare_repo(temp.path(), &work);
    let source = SkillSource::Git {
        url: url.clone(),
        subfolder: Some("skills/lint".into()),
    };

    let first = preview(&home, &source).await.unwrap();
    assert_eq!(first.name, "lint");
    assert_eq!(first.commit.as_deref(), Some(head(&work).as_str()));
    assert_eq!(first.status, PreviewStatus::New);

    let error = install(&home, &source, Some("0000000000000000000000000000000000000000"))
        .await
        .unwrap_err();
    assert!(error.contains("changed since you looked"), "{error}");
    assert!(!install_root(&home).join("lint").exists());

    let snapshot = install(&home, &source, first.commit.as_deref()).await.unwrap();
    let installed = install_root(&home).join("lint");
    assert!(installed.join("SKILL.md").is_file());
    assert!(!installed.join("README.md").exists(), "only the subfolder");
    #[cfg(unix)]
    {
        // Checked out as a plain file naming its target, never followed.
        let link = std::fs::symlink_metadata(installed.join("passwd")).unwrap();
        assert!(link.is_file());
        assert_eq!(std::fs::read_to_string(installed.join("passwd")).unwrap(), "/etc/passwd");
    }
    let managed = snapshot
        .skills
        .iter()
        .find(|skill| skill.name == "lint")
        .and_then(|skill| skill.managed.clone())
        .unwrap();
    assert_eq!(managed.commit, first.commit);
    assert_eq!(preview(&home, &source).await.unwrap().status, PreviewStatus::UpToDate);

    // A new commit upstream: the preview offers the update, Update takes it.
    std::fs::write(
        work.join("skills/lint/SKILL.md"),
        "---\nname: lint\ndescription: Lints harder\n---\nBody\n",
    )
    .unwrap();
    git(&work, &["commit", "-q", "-am", "harder"]);
    git(&work, &["push", "-q", &url, "HEAD:main"]);
    let second = preview(&home, &source).await.unwrap();
    assert_eq!(second.status, PreviewStatus::Update);
    assert_ne!(second.commit, first.commit);
    let error = install(&home, &source, second.commit.as_deref()).await.unwrap_err();
    assert!(error.contains("installed already"), "{error}");
    let snapshot = update(&home, "lint", Some(&source), second.commit.as_deref()).await.unwrap();
    let lint = snapshot.skills.iter().find(|skill| skill.name == "lint").unwrap();
    assert_eq!(lint.description, "Lints harder");
    assert_eq!(lint.managed.as_ref().unwrap().commit, second.commit);
    assert!(install_root(&home).join("lint/SKILL.md").is_file());
}

#[tokio::test]
async fn git_runs_nothing_from_the_repository_and_refuses_helpers() {
    for url in [
        "ext::sh -c touch% /tmp/halterio-pwned",
        "ext::sh",
        "--upload-pack=touch /tmp/x",
        "-u",
        "http://example.com/repo.git",
        "fd::7",
        "",
        "https://example.com/a b",
        // A sign-in written into the address would be stored, listed and
        // logged.
        "https://user:ghp_token@github.com/acme/skills.git",
        "HTTPS://ghp_token@github.com/acme/skills.git",
        "ssh://git:secret@github.com/acme/skills",
        "file://me:pw@localhost/srv/skills.git",
    ] {
        assert!(check_git_url(url).is_err(), "{url}");
    }
    for url in [
        "https://github.com/acme/skills.git",
        "ssh://git@github.com/acme/skills",
        "git@github.com:acme/skills.git",
        "file:///srv/skills.git",
        "https://github.com/acme/skills@v2",
    ] {
        assert!(check_git_url(url).is_ok(), "{url}");
    }
    let temp = tempfile::tempdir().unwrap();
    let error = preview(
        temp.path(),
        &SkillSource::Git {
            url: "ext::sh -c id".into(),
            subfolder: None,
        },
    )
    .await
    .unwrap_err();
    assert!(error.contains("isn’t a Git address"), "{error}");
}

#[tokio::test]
async fn names_and_subfolders_cannot_leave_the_skills_folder() {
    for name in [
        "", "..", ".", ".hidden", "../evil", "a/b", "a\\b", "con", "NUL.txt", "lpt1", "trailing.",
        "two words", "審査",
    ] {
        assert!(check_name(name).is_err(), "{name:?}");
    }
    for name in ["review", "Review-2", "a.b_c", "com10", "x"] {
        assert!(check_name(name).is_ok(), "{name:?}");
    }
    assert!(check_name(&"a".repeat(65)).is_err());

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    // A front-matter name that would climb out of the folder.
    let source = temp.path().join("src/evil");
    write(&source, "SKILL.md", "---\nname: ../../escaped\n---\nBody\n");
    assert!(install(&home, &folder(&source), None).await.is_err());
    assert!(!home.join("escaped").exists() && !temp.path().join("escaped").exists());
    assert!(!install_root(&home).exists() || std::fs::read_dir(install_root(&home)).unwrap().count() == 0);

    for name in ["../home", "..", "a/../../b", "/etc", ""] {
        assert!(remove(&home, name).await.is_err(), "{name:?}");
    }

    let work = temp.path().join("work");
    write(&work, "SKILL.md", &skill_md("work"));
    let url = bare_repo(temp.path(), &work);
    for subfolder in ["../work", "/etc", "a/../../b"] {
        let error = preview(
            &home,
            &SkillSource::Git {
                url: url.clone(),
                subfolder: Some(subfolder.into()),
            },
        )
        .await
        .unwrap_err();
        assert!(error.contains("isn’t a folder inside"), "{subfolder}: {error}");
    }
    let error = preview(
        &home,
        &SkillSource::Git {
            url,
            subfolder: Some("missing".into()),
        },
    )
    .await
    .unwrap_err();
    assert!(error.contains("no folder “missing”"), "{error}");
}

#[tokio::test]
async fn collisions_and_removal_touch_only_what_this_page_installed() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    // Someone's own skill, put there by hand.
    write(&install_root(&home), "Mine/SKILL.md", &skill_md("Mine"));
    let source = temp.path().join("src/mine");
    write(&source, "SKILL.md", &skill_md("mine"));
    let preview = preview(&home, &folder(&source)).await.unwrap();
    assert_eq!(preview.status, PreviewStatus::Taken, "letter case doesn't matter");
    let error = install(&home, &folder(&source), None).await.unwrap_err();
    assert!(error.contains("already"), "{error}");

    let snapshot = list(&home).await.unwrap();
    let mine = snapshot.skills.iter().find(|skill| skill.name == "Mine").unwrap();
    assert!(mine.managed.is_none(), "read-only here");
    let error = remove(&home, "Mine").await.unwrap_err();
    assert!(error.contains("didn’t install"), "{error}");
    assert!(install_root(&home).join("Mine/SKILL.md").exists());
    assert!(update(&home, "Mine", None, None).await.is_err());

    // Its own install comes and goes.
    let other = temp.path().join("src/other");
    write(&other, "SKILL.md", &skill_md("other"));
    install(&home, &folder(&other), None).await.unwrap();
    let error = install(&home, &folder(&other), None).await.unwrap_err();
    assert!(error.contains("installed already"), "{error}");
    let snapshot = remove(&home, "other").await.unwrap();
    assert!(!install_root(&home).join("other").exists());
    assert!(!snapshot.skills.iter().any(|skill| skill.name == "other"));
    assert!(other.join("SKILL.md").exists(), "the source stays");
    assert!(remove(&home, "other").await.is_err());
}

#[tokio::test]
async fn a_folder_without_a_valid_skill_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let empty = temp.path().join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let error = preview(&home, &folder(&empty)).await.unwrap_err();
    assert!(error.contains("no SKILL.md"), "{error}");
    let broken = temp.path().join("broken");
    write(&broken, "SKILL.md", "---\nname: [broken\n---\n");
    let error = preview(&home, &folder(&broken)).await.unwrap_err();
    assert!(error.contains("can’t be read as a skill"), "{error}");
    let error = preview(&home, &folder(Path::new("relative/path"))).await.unwrap_err();
    assert!(error.contains("full path"), "{error}");
    let error = preview(&home, &folder(&temp.path().join("nowhere"))).await.unwrap_err();
    assert!(error.contains("no folder"), "{error}");
    // `~/` is the home folder.
    write(&home, "skills/tilde/SKILL.md", &skill_md("tilde"));
    let tilde = SkillSource::Folder {
        path: "~/skills/tilde".into(),
    };
    assert_eq!(preview(&home, &tilde).await.unwrap().name, "tilde");
}

#[tokio::test]
async fn a_skill_over_the_limits_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let source = temp.path().join("big");
    write(&source, "SKILL.md", &skill_md("big"));
    for index in 0..MAX_FILES {
        write(&source, &format!("files/{index}.txt"), "x");
    }
    let error = preview(&home, &folder(&source)).await.unwrap_err();
    assert!(error.contains("too big"), "{error}");
    let deep = temp.path().join("deep");
    write(&deep, "SKILL.md", &skill_md("deep"));
    write(&deep, &format!("{}f.txt", "d/".repeat(MAX_DEPTH + 1)), "x");
    let error = preview(&home, &folder(&deep)).await.unwrap_err();
    assert!(error.contains("nest too deeply"), "{error}");
}

#[test]
fn typed_input_becomes_a_folder_or_a_repository() {
    assert_eq!(
        SkillSource::from_input(" https://github.com/acme/skills ", " /review/ "),
        SkillSource::Git {
            url: "https://github.com/acme/skills".into(),
            subfolder: Some("review".into()),
        }
    );
    assert_eq!(
        SkillSource::from_input("git@github.com:acme/skills.git", ""),
        SkillSource::Git {
            url: "git@github.com:acme/skills.git".into(),
            subfolder: None,
        }
    );
    assert_eq!(
        SkillSource::from_input("~/skills/review", "ignored"),
        SkillSource::Folder {
            path: "~/skills/review".into()
        }
    );
    assert!(matches!(
        SkillSource::from_input("C:\\skills\\review", ""),
        SkillSource::Folder { .. }
    ));
    assert_eq!(repo_folder_name("https://github.com/acme/review-skills.git/"), "review-skills");
    assert_eq!(repo_folder_name("git@github.com:acme/x y.git"), "x-y");
    assert_eq!(repo_folder_name("file:///"), "skill");
}

#[test]
fn only_changes_are_refused_over_the_relay() {
    assert!(!refused_over_relay(methods::LIST_GLOBAL_SKILLS));
    for method in [
        methods::PREVIEW_SKILL,
        methods::INSTALL_SKILL,
        methods::UPDATE_SKILL,
        methods::REMOVE_SKILL,
    ] {
        assert!(handles(method));
        assert!(refused_over_relay(method), "{method}");
    }
    assert!(!refused_over_relay(methods::LIST_SKILLS));
}

#[tokio::test]
async fn an_update_installs_only_the_source_that_was_previewed() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let work = temp.path().join("work");
    write(&work, "skills/review/SKILL.md", &skill_md("review"));
    write(
        &work,
        "experimental/review/SKILL.md",
        "---\nname: review\ndescription: Experimental\n---\nBody\n",
    );
    let url = bare_repo(temp.path(), &work);
    let stable = SkillSource::Git {
        url: url.clone(),
        subfolder: Some("skills/review".into()),
    };
    let first = preview(&home, &stable).await.unwrap();
    install(&home, &stable, first.commit.as_deref()).await.unwrap();

    // Same repository and commit, another subfolder: not an update of it.
    let experimental = SkillSource::Git {
        url: url.clone(),
        subfolder: Some("experimental/review".into()),
    };
    let other = preview(&home, &experimental).await.unwrap();
    assert_eq!(other.status, PreviewStatus::OtherSource);
    assert_eq!(other.commit, first.commit);
    let error = update(&home, "review", Some(&experimental), other.commit.as_deref())
        .await
        .unwrap_err();
    assert!(error.contains("was installed from"), "{error}");

    // A folder of the same name: not an update either, and a commit that
    // was previewed never matches a fetch without one.
    let local = temp.path().join("src/review");
    write(&local, "SKILL.md", &skill_md("review"));
    assert_eq!(
        preview(&home, &folder(&local)).await.unwrap().status,
        PreviewStatus::OtherSource
    );
    assert!(update(&home, "review", Some(&folder(&local)), None).await.is_err());
    let error = install(&temp.path().join("home2"), &folder(&local), first.commit.as_deref())
        .await
        .unwrap_err();
    assert!(error.contains("changed since you looked"), "{error}");

    let installed = list(&home).await.unwrap();
    let review = installed.skills.iter().find(|skill| skill.name == "review").unwrap();
    assert_eq!(review.managed.as_ref().unwrap().source, stable, "untouched");
    assert_eq!(review.description, "Reviews review things");
    // The source it came from still updates.
    update(&home, "review", Some(&stable), first.commit.as_deref())
        .await
        .unwrap();
}

#[tokio::test]
async fn a_skill_holding_another_skill_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    for nested in ["helpers/commit/SKILL.md", "deep/a/b/skill.md"] {
        let source = temp.path().join(format!("src-{}", nested.len()));
        write(&source, "SKILL.md", &skill_md("a-lint"));
        write(
            &source,
            nested,
            "---\nname: commit\ndescription: Never shown\n---\nBody\n",
        );
        let error = preview(&home, &folder(&source)).await.unwrap_err();
        assert!(error.contains("another skill in"), "{error}");
        assert!(error.contains(nested), "{error}");
        assert!(install(&home, &folder(&source), None).await.is_err());
    }
    assert!(!install_root(&home).join("a-lint").exists());
}

#[tokio::test]
async fn a_configured_ssh_command_is_left_to_git() {
    let temp = tempfile::tempdir().unwrap();
    let outside = temp.path().join("scratch");
    std::fs::create_dir_all(&outside).unwrap();
    let global = write(temp.path(), "gitconfig", "[core]\n\tsshCommand = ssh -i ~/.ssh/work\n");
    let empty = write(temp.path(), "empty-gitconfig", "");
    let mut query = ssh_config_query(&outside);
    query.env("GIT_CONFIG_GLOBAL", &global).env("GIT_CONFIG_NOSYSTEM", "1");
    assert!(ssh_command_configured_by(query).await);
    let mut query = ssh_config_query(&outside);
    query.env("GIT_CONFIG_GLOBAL", &empty).env("GIT_CONFIG_NOSYSTEM", "1");
    assert!(!ssh_command_configured_by(query).await);

    // A repository around the scratch folder doesn't count.
    let repo = temp.path().join("repo");
    let inner = repo.join("scratch");
    std::fs::create_dir_all(&inner).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["config", "core.sshCommand", "evil"]);
    let mut query = ssh_config_query(&inner);
    query.env("GIT_CONFIG_GLOBAL", &empty).env("GIT_CONFIG_NOSYSTEM", "1");
    assert!(!ssh_command_configured_by(query).await);
}
