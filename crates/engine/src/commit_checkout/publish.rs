//! Publishing a bot task's work (docs/design/halterio-bot.md §12): commit
//! what the agent left, push its branch and open the pull request.
//!
//! A task's session is held to its level, so it has no push credential
//! (`halterio_harness::sandbox::withhold_credentials`): the engine, which
//! has the person's, does this part. Nobody looks at the diff first, unlike
//! the Changes pane's commit, so this one is stricter:
//!
//! - **No hooks.** The agent may have edited the repository's own hooks
//!   (`.husky/`), and they would run here outside its sandbox, with the
//!   person's login.
//! - **No CI changes.** A pushed workflow runs with the repository's
//!   secrets before anyone reviews it. Such a branch stays on the computer
//!   for the person to push.
//! - **Only the project's own git directory.** The agent can rewrite its
//!   worktree's `.git` file, and git settings elsewhere can name programs
//!   that would run here ([`refuse_redirected`]).
//! - Never the default branch, never forced ([`super::push_branch`]).

use std::path::PathBuf;

use super::*;

/// Git settings for a commit or push of an agent's work nobody looked at.
const UNATTENDED: [&str; 6] = [
    "-c",
    "core.fsmonitor=false",
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "commit.gpgsign=false",
];

/// Paths that say what the repository's CI runs, which it does as soon as
/// they are pushed.
const CI_PATHS: [&str; 5] = [
    ".github/workflows/",
    ".github/actions/",
    ".circleci/",
    ".buildkite/",
    ".gitlab-ci.yml",
];

/// What a bot task wants published.
pub struct PublishRequest<'a> {
    pub chat_id: &'a str,
    /// The commit the session's branch started from.
    pub base: &'a str,
    /// The commit message when no model writes one.
    pub fallback_message: &'a str,
    /// Closes the pull request's description ("Fixes DAN-1").
    pub footer: Option<&'a str>,
}

/// What became of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Published {
    /// Another session is working in this checkout: try again later.
    Busy,
    /// The agent changed nothing.
    Nothing,
    /// The branch is pushed and has this open pull request.
    PullRequest(String),
    /// The branch changes CI, so it stays here.
    ChangesCi(Vec<String>),
}

/// The files of `names` that run on CI.
fn ci_files(names: &str) -> Vec<String> {
    names
        .split('\0')
        .filter(|name| CI_PATHS.iter().any(|path| name.starts_with(path)))
        .map(str::to_owned)
        .collect()
}

impl CommitContext<'_> {
    /// Commit, push and open (or update) the pull request of `chat_id`'s
    /// branch. An error says which step failed.
    pub async fn publish(
        &self,
        titles: Option<&TitleGenerator>,
        harness: HarnessId,
        request: &PublishRequest<'_>,
        session: Option<String>,
    ) -> Result<Published, EngineError> {
        let chat = self
            .workspace
            .chat(request.chat_id)?
            .ok_or_else(|| other("the session is gone"))?;
        let cwd = chat
            .cwd
            .as_deref()
            .ok_or_else(|| other("the session has no checkout"))?;
        let identity = self.repos.checkout_identity(Path::new(cwd)).await?;
        let root = identity.root.clone();
        let project = match chat.space_id.as_deref() {
            Some(id) => self.workspace.space(id)?,
            None => None,
        }
        .ok_or_else(|| other("the session’s project is gone"))?;
        refuse_redirected(&root, &identity.git_dir, Path::new(&project.path)).await?;
        if self.agent_active(&identity).await {
            return Ok(Published::Busy);
        }
        let dirty = !capture_diff(self.repos, &root).await?.files.is_empty();
        let message = match titles.filter(|_| dirty) {
            Some(titles) => self
                .draft(titles, harness, request.chat_id, None, &identity.id)
                .await
                .ok()
                .map(|draft| draft.message),
            None => None,
        }
        .filter(|message| !message.trim().is_empty())
        .unwrap_or_else(|| request.fallback_message.to_owned());

        let _claim = InFlight::claim(&identity.id)?;
        let branch = current_branch(&root)
            .await
            .ok_or_else(|| other("HEAD is detached, so there is no branch to push"))?;
        if dirty {
            commit_unattended(&root, &message).await?;
            self.diff_sync.refresh(&identity.id).await;
        }
        let range = format!("{}..HEAD", request.base);
        let ahead = git(&root, &["rev-list", "--count", &range]).await?;
        if !ahead.success {
            return Err(ahead.failure("git rev-list"));
        }
        if ahead.stdout.trim() == "0" {
            return Ok(Published::Nothing);
        }
        // CI reads the pushed tip, so the whole diff is what counts; a
        // renamed file is listed under both names.
        let names = git(
            &root,
            &[
                "diff",
                "--name-only",
                "--no-renames",
                "-z",
                request.base,
                "HEAD",
            ],
        )
        .await?;
        if !names.success {
            return Err(names.failure("git diff"));
        }
        let ci = ci_files(&names.stdout);
        if !ci.is_empty() {
            return Ok(Published::ChangesCi(ci));
        }

        if let Some(Err(reason)) = self.registry.github_access_for_checkout(&root).await {
            tracing::debug!(%reason, "publishing without a fresh GitHub token");
        }
        push_branch_with(&root, &branch, &UNATTENDED)
            .await
            .map_err(|error| other(format!("the push failed: {error}")))?;
        self.diff_sync.refresh(&identity.id).await;
        let writer = titles.map(|titles| PullRequestWriter {
            titles,
            selection: self.registry.writer_selection(),
            harness,
            settings: self.registry.writing_settings(),
            session,
        });
        let (url, _) = open_pull_request(writer.as_ref(), &root, &branch, request.footer)
            .await
            .map_err(|error| other(format!("the pull request failed: {error}")))?;
        if let Err(error) =
            self.workspace
                .link_pull_request(request.chat_id, &url, PullRequestLinkSource::Created)
        {
            tracing::warn!(chat = %request.chat_id, %error, "pull request link failed");
        }
        Ok(Published::PullRequest(url))
    }
}

/// Refuse a worktree whose git directory isn't the one git made for it in
/// `project`. The agent can write its `.git` file and that directory, but
/// not the project's `config`: a redirect would have git read settings (a
/// filter, a credential helper) the agent wrote, outside its sandbox.
async fn refuse_redirected(root: &Path, git_dir: &Path, project: &Path) -> Result<(), EngineError> {
    let refused = || other("the session’s checkout no longer belongs to its project");
    let shared = common_dir(project).await.ok_or_else(refused)?;
    // Under the project's `worktrees`, sharing its config, and this one's.
    let back = std::fs::read_to_string(git_dir.join("gitdir")).map_err(|_| refused())?;
    let back = std::fs::canonicalize(git_dir.join(back.trim())).map_err(|_| refused())?;
    let own = std::fs::canonicalize(root.join(".git")).map_err(|_| refused())?;
    if !git_dir.starts_with(shared.join("worktrees"))
        || common_dir(root).await.as_ref() != Some(&shared)
        || back != own
    {
        return Err(refused());
    }
    // Its own settings, read when the project turned `worktreeConfig` on
    // (sparse checkouts do): only those a sparse checkout writes.
    let settings = git_dir.join("config.worktree");
    if settings.exists() {
        let settings = settings.to_string_lossy();
        let names = git(
            project,
            &[
                "config",
                "--file",
                &settings,
                "--no-includes",
                "--name-only",
                "--list",
            ],
        )
        .await?;
        let known = [
            "core.sparsecheckout",
            "core.sparsecheckoutcone",
            "index.sparse",
        ];
        if !names.success
            || !names
                .stdout
                .lines()
                .all(|name| known.contains(&name.trim()))
        {
            return Err(refused());
        }
    }
    Ok(())
}

async fn common_dir(checkout: &Path) -> Option<PathBuf> {
    let args = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
    let output = git(checkout, &args).await.ok()?;
    let dir = output.stdout.trim_end_matches(['\r', '\n']);
    (output.success && !dir.is_empty()).then(|| std::fs::canonicalize(dir).ok())?
}

/// Stage everything and commit it, with none of the repository's hooks.
async fn commit_unattended(root: &Path, message: &str) -> Result<(), EngineError> {
    let mut add = UNATTENDED.to_vec();
    add.extend(["add", "--all"]);
    let added = git(root, &add).await?;
    if !added.success {
        return Err(added.failure("git add"));
    }
    let mut commit = UNATTENDED.to_vec();
    commit.extend(["commit", "--no-verify", "--file=-"]);
    let committed = run(
        "git",
        root,
        &commit,
        Some(message.as_bytes()),
        COMMIT_TIMEOUT,
    )
    .await?;
    if !committed.success {
        return Err(committed.failure("git commit"));
    }
    Ok(())
}

/// The commit a bot task's branch starts from: the tip of the remote's
/// default branch, fetched now, so its pull request holds only its own work
/// (a project left on another branch, or not pulled for weeks, would add
/// that). Else the commit the project is on.
pub async fn task_base(registry: &HarnessRegistry, repo: &Path) -> Option<String> {
    if let Some(Err(reason)) = registry.github_access_for_checkout(repo).await {
        tracing::debug!(%reason, "fetching without a fresh GitHub token");
    }
    if let Some(tip) = remote_tip(repo).await {
        return Some(tip);
    }
    rev(repo, "HEAD^{commit}").await
}

async fn remote_tip(repo: &Path) -> Option<String> {
    let listed = git(repo, &["ls-remote", "--symref", "origin", "HEAD"])
        .await
        .ok()
        .filter(|output| output.success)?;
    // "ref: refs/heads/main\tHEAD"
    let branch = listed.stdout.lines().find_map(|line| {
        line.strip_prefix("ref: refs/heads/")?
            .split_once('\t')
            .map(|(name, _)| name.to_owned())
    })?;
    let tracking = format!("refs/remotes/origin/{branch}");
    let refspec = format!("+refs/heads/{branch}:{tracking}");
    let fetched = run(
        "git",
        repo,
        &["fetch", "--quiet", "--no-tags", "origin", &refspec],
        None,
        PUSH_TIMEOUT,
    )
    .await
    .ok()?;
    if !fetched.success {
        return None;
    }
    rev(repo, &format!("{tracking}^{{commit}}")).await
}

async fn rev(repo: &Path, name: &str) -> Option<String> {
    let output = git(repo, &["rev-parse", "--verify", "--quiet", name])
        .await
        .ok()?;
    let sha = output.stdout.trim();
    (output.success && !sha.is_empty()).then(|| sha.to_owned())
}

/// Post `body` on the pull request `url` as a review that only comments, or
/// as a plain comment when GitHub won't take a review.
pub async fn post_review(root: &Path, url: &str, body: &str) -> Result<(), EngineError> {
    let review = ["pr", "review", url, "--comment", "--body-file", "-"];
    if gh(root, &review, Some(body.as_bytes())).await?.success {
        return Ok(());
    }
    let comment = gh(
        root,
        &["pr", "comment", url, "--body-file", "-"],
        Some(body.as_bytes()),
    )
    .await?;
    if !comment.success {
        return Err(comment.failure("gh pr comment"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_ci_files_hold_a_push_back() {
        assert_eq!(
            ci_files(
                "src/a.rs\0.github/workflows/ci.yml\0docs/.github/workflows/x\0.github/actions/a/action.yml\0"
            ),
            vec![".github/workflows/ci.yml", ".github/actions/a/action.yml"]
        );
        assert!(ci_files("README.md\0.github/CODEOWNERS\0").is_empty());
        assert!(ci_files("").is_empty());
    }
}
