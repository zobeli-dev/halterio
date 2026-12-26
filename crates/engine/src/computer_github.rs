//! GitHub access on a Cloud computer (HC11, docs/design/cloud-device.md,
//! "Cloud computer API keys"): the repositories its Cloud chats clone.
//!
//! A Cloud computer is the person's own machine, so its git setup stays its
//! own. What Halterio adds is narrow:
//!
//! - **Per repository.** The vault mints an App installation token for one
//!   repository at a time (`github` grant with `repo`), through the computer's
//!   vault identity. The edge lets a computer's identity ask only for the
//!   repositories a person's app allowed it (`allow_computer_repo`, sent when
//!   the app asks for a clone or a Cloud chat); the token reaches only that
//!   one.
//! - **One store line per repository** in `{data_dir}/cloud/github-repos`
//!   (0600), read by git's `store` helper with `useHttpPath`, so the token for
//!   one repository is never offered for another. A helper the person set up
//!   (`gh auth setup-git`) stays first; ours is added after it, never in its
//!   place.
//! - **`gh` too**, so an agent can open pull requests: the same token in a
//!   `hosts.yml` of the repository's own (`{data_dir}/cloud/gh/{owner}/{name}`,
//!   0700), handed to a run in that checkout as `GH_CONFIG_DIR`. Only when the
//!   person hasn't signed `gh` in on the machine themselves (then theirs is
//!   used, as it is). Pull requests opened this way are by the App.
//! - **When.** Before a clone or fetch the app asks for (`CloneRepo`), and
//!   at every run start in a GitHub checkout, so a token (an hour) is fresh
//!   for the turn; the broker re-mints the ones in use before they expire.

use std::path::{Path, PathBuf};

/// `{data_dir}/cloud/github-repos` — the per-repository credential store.
pub fn store_path(data_dir: &Path) -> PathBuf {
    data_dir.join("cloud").join("github-repos")
}

/// `{data_dir}/cloud/gh/{owner}/{name}` — the `GH_CONFIG_DIR` a run in a
/// clone of `repo` gets: gh keeps one token per host, and each repository's
/// token reaches only that repository.
pub fn gh_config_dir(data_dir: &Path, repo: &str) -> PathBuf {
    let mut dir = data_dir.join("cloud").join("gh");
    for part in repo.to_ascii_lowercase().split('/') {
        dir.push(if matches!(part, "" | "." | "..") {
            "_"
        } else {
            part
        });
    }
    dir
}

/// The store with `repo`'s lines replaced by `token`'s (the `.git` URL git
/// clones with, and the bare one a remote may use), other repositories'
/// lines kept. Pure.
pub fn with_repo_token(existing: &str, repo: &str, token: &str) -> String {
    let prefix = |line: &str| -> Option<String> {
        let rest = line.trim().split_once('@')?.1;
        let path = rest.strip_prefix("github.com/")?;
        Some(
            path.strip_suffix(".git")
                .unwrap_or(path)
                .to_ascii_lowercase(),
        )
    };
    let wanted = repo.to_ascii_lowercase();
    let mut out: Vec<String> = existing
        .lines()
        .filter(|line| !line.trim().is_empty())
        .filter(|line| prefix(line).as_deref() != Some(wanted.as_str()))
        .map(str::to_owned)
        .collect();
    out.push(format!(
        "https://x-access-token:{token}@github.com/{repo}.git"
    ));
    out.push(format!("https://x-access-token:{token}@github.com/{repo}"));
    let mut text = out.join("\n");
    text.push('\n');
    text
}

/// Point git at the store for github.com (after any helper already there)
/// and match credentials by path. Idempotent; `false` when git refused.
pub async fn configure_git(home: &Path, store: &Path) -> bool {
    let helper_key = "credential.https://github.com.helper";
    let path_key = "credential.https://github.com.useHttpPath";
    let ours = format!("store --file=\"{}\"", store.display());
    let git = |args: &[&str]| {
        let mut cmd = tokio::process::Command::new("git");
        cmd.args(args)
            .env("HOME", home)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        cmd
    };
    let helpers = match git(&["config", "--global", "--get-all", helper_key])
        .output()
        .await
    {
        Ok(out) => String::from_utf8_lossy(&out.stdout).into_owned(),
        Err(error) => {
            tracing::warn!(%error, "cloud computer: git is not runnable");
            return false;
        }
    };
    let mut steps: Vec<Vec<String>> = vec![vec![
        "config".into(),
        "--global".into(),
        path_key.into(),
        "true".into(),
    ]];
    if !helpers.lines().any(|line| line.trim() == ours) {
        steps.push(vec![
            "config".into(),
            "--global".into(),
            "--add".into(),
            helper_key.into(),
            ours.clone(),
        ]);
    }
    for step in steps {
        let args: Vec<&str> = step.iter().map(String::as_str).collect();
        match git(&args).output().await {
            Ok(out) if out.status.success() => {}
            Ok(out) => {
                tracing::warn!(stderr = %String::from_utf8_lossy(&out.stderr).trim(),
                    "cloud computer: git config failed");
                return false;
            }
            Err(error) => {
                tracing::warn!(%error, "cloud computer: git is not runnable");
                return false;
            }
        }
    }
    true
}

/// The GitHub repository (`owner/name`) a checkout's `origin` points at.
pub async fn origin_repo(cwd: &Path) -> Option<String> {
    let out = tokio::process::Command::new("git")
        .args(["remote", "get-url", "origin"])
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .await
        .ok()
        .filter(|out| out.status.success())?;
    crate::runner::github_full_name(String::from_utf8_lossy(&out.stdout).trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_repository_has_its_own_gh_config_dir() {
        let data = Path::new("/data");
        assert_eq!(
            gh_config_dir(data, "Acme/App"),
            Path::new("/data/cloud/gh/acme/app")
        );
        assert_ne!(
            gh_config_dir(data, "acme/app"),
            gh_config_dir(data, "acme/site")
        );
    }

    #[test]
    fn a_repository_line_is_replaced_and_others_kept() {
        let first = with_repo_token("", "acme/app", "t1");
        assert_eq!(
            first,
            "https://x-access-token:t1@github.com/acme/app.git\nhttps://x-access-token:t1@github.com/acme/app\n"
        );
        let both = with_repo_token(&first, "acme/site", "t2");
        let renewed = with_repo_token(&both, "ACME/App", "t3");
        assert!(!renewed.contains("t1@"), "{renewed}");
        assert!(renewed.contains("t2@github.com/acme/site.git"), "{renewed}");
        assert!(renewed.contains("t3@github.com/ACME/App.git"), "{renewed}");
        assert_eq!(renewed.lines().count(), 4);
    }

    #[tokio::test]
    async fn git_gets_the_store_after_the_persons_own_helper() {
        let home = tempfile::tempdir().unwrap();
        let store = home.path().join("store");
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .args(args)
                .env("HOME", home.path())
                .output()
                .unwrap()
        };
        git(&[
            "config",
            "--global",
            "credential.https://github.com.helper",
            "!gh auth git-credential",
        ]);
        assert!(configure_git(home.path(), &store).await);
        assert!(configure_git(home.path(), &store).await, "idempotent");
        let helpers = git(&[
            "config",
            "--global",
            "--get-all",
            "credential.https://github.com.helper",
        ]);
        let helpers = String::from_utf8_lossy(&helpers.stdout);
        let lines: Vec<&str> = helpers.lines().collect();
        assert_eq!(lines.len(), 2, "{helpers}");
        assert_eq!(lines[0], "!gh auth git-credential");
        assert!(lines[1].starts_with("store --file="), "{helpers}");
        let by_path = git(&[
            "config",
            "--global",
            "credential.https://github.com.useHttpPath",
        ]);
        assert_eq!(String::from_utf8_lossy(&by_path.stdout).trim(), "true");
    }
}
