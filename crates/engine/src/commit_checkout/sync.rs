//! The session card's Pull and Push: how a checkout's branch stands against
//! its remote (`GetCheckoutUpstream`), and a fast-forward pull of it
//! (`PullCheckout`).
//!
//! Pull brings in the branch's upstream (`@{upstream}`), fast-forward only:
//! a branch that moved on both sides is left for the person or an agent to
//! merge or rebase, so a button never writes a merge commit or a conflict.
//! Push counts what HEAD has that the branch's push target lacks, which is
//! the same-named branch on its push remote (see `push_branch`), not the
//! upstream: a worktree branch made from `origin/main` tracks `main` but
//! pushes to a branch of its own name.

use std::collections::HashMap;
use std::time::Instant;

use halterio_proto::commit_checkout::{
    CheckoutUpstream, PullCheckoutOutcome, PullCheckoutRequest, UPSTREAM_FETCH_INTERVAL_SECS,
};

use super::*;

/// A pull's own fetch and fast-forward, checkout hooks included.
const PULL_TIMEOUT: Duration = Duration::from_secs(180);
/// A status fetch: the card shows the last counts while it runs.
const FETCH_TIMEOUT: Duration = Duration::from_secs(60);

/// When each repository (by git dir) was last fetched for a status.
static LAST_FETCH: LazyLock<Mutex<HashMap<String, Instant>>> = LazyLock::new(Default::default);

/// Whether a status fetch of `key` is due, marking it fetched if so: several
/// windows watching one checkout fetch once per interval.
fn claim_fetch(key: &str, now: Instant) -> bool {
    let mut last = LAST_FETCH.lock().unwrap_or_else(|e| e.into_inner());
    let due = last.get(key).is_none_or(|at| {
        now.saturating_duration_since(*at).as_secs() >= UPSTREAM_FETCH_INTERVAL_SECS
    });
    if due {
        last.insert(key.to_owned(), now);
    }
    due
}

/// `rev-parse` of `spec`, `None` when it names nothing.
async fn resolve(root: &Path, args: &[&str]) -> Option<String> {
    git(root, args)
        .await
        .ok()
        .filter(|output| output.success)
        .map(|output| output.stdout.trim().to_owned())
        .filter(|text| !text.is_empty())
}

/// Commits reachable from `include` but from none of `exclude`.
async fn count(root: &Path, include: &str, exclude: &[&str]) -> u32 {
    let mut args = vec!["rev-list", "--count", include];
    if !exclude.is_empty() {
        args.push("--not");
        args.extend(exclude);
    }
    git(root, &args)
        .await
        .ok()
        .filter(|output| output.success)
        .and_then(|output| output.stdout.trim().parse().ok())
        .unwrap_or(0)
}

/// The branch's upstream as `remote/branch` (`@{upstream}`), if set.
async fn upstream_ref(root: &Path) -> Option<String> {
    resolve(
        root,
        &[
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            "@{upstream}",
        ],
    )
    .await
}

/// Whether Halterio would refuse to push `branch` ([`refuse_default_branch`]).
async fn push_refused(root: &Path, branch: &str) -> bool {
    let remote = push_remote(root, branch).await.ok();
    refuse_default_branch(root, remote.as_deref(), branch)
        .await
        .is_err()
}

/// `GetCheckoutUpstream`.
pub async fn upstream(
    repos: &Repos,
    path: &Path,
    fetch: bool,
) -> Result<CheckoutUpstream, EngineError> {
    let identity = repos.checkout_identity(path).await?;
    let root = identity.root.as_path();
    let branch = current_branch(root).await;
    let upstream = upstream_ref(root).await;
    let mut status = CheckoutUpstream {
        checkout_id: identity.id.clone(),
        branch: branch.clone(),
        upstream: upstream.clone(),
        ..CheckoutUpstream::default()
    };
    let Some(branch) = branch else {
        // Detached: nothing to pull into or push from.
        return Ok(status);
    };
    let push_remote = push_remote(root, &branch).await.ok();
    if fetch {
        // The upstream's remote, else the one Push would use.
        let remote = match upstream.as_deref() {
            Some(_) => git_config(root, &format!("branch.{branch}.remote"))
                .await
                .filter(|remote| remote != "."),
            None => None,
        }
        .or_else(|| push_remote.clone());
        if let Some(remote) = remote
            && claim_fetch(&identity.git_dir.to_string_lossy(), Instant::now())
        {
            let fetched = run(
                "git",
                root,
                &["fetch", "--quiet", "--no-tags", "--", &remote],
                None,
                FETCH_TIMEOUT,
            )
            .await;
            status.fetch_error = match fetched {
                Ok(output) if output.success => None,
                Ok(output) => Some(output.failure("git fetch").to_string()),
                Err(error) => Some(error.to_string()),
            };
        }
    }
    if let Some(upstream) = upstream.as_deref() {
        status.behind = count(root, upstream, &["HEAD"]).await;
    }
    // What Push sends: HEAD against the same-named branch on the push
    // remote, else the upstream, else every remote branch.
    let target = match push_remote.as_deref() {
        Some(remote) => {
            let candidate = format!("refs/remotes/{remote}/{branch}");
            resolve(root, &["rev-parse", "--verify", "--quiet", &candidate])
                .await
                .map(|_| candidate)
        }
        None => None,
    };
    status.ahead = match target.as_deref().or(upstream.as_deref()) {
        Some(target) => count(root, "HEAD", &[target]).await,
        None => count(root, "HEAD", &["--remotes"]).await,
    };
    status.push_refused = push_refused(root, &branch).await;
    Ok(status)
}

/// Git's refusal to fast-forward, as the person reads it.
fn pull_failure(output: &Output, branch: &str, upstream: &str) -> EngineError {
    let text = format!("{}\n{}", output.stderr, output.stdout);
    if text.contains("Not possible to fast-forward")
        || text.contains("not possible to fast-forward")
        || text.contains("Diverging branches")
    {
        return other(format!(
            "{branch} and {upstream} have both moved on, and Pull only fast-forwards; merge or rebase it in a terminal, or ask an agent"
        ));
    }
    output.failure("git pull")
}

impl CommitContext<'_> {
    /// `PullCheckout`: fast-forward the checkout's branch to its upstream.
    /// Refused while an agent works in the checkout, like a commit; git
    /// itself refuses when uncommitted changes would be overwritten.
    pub async fn pull(
        &self,
        request: &PullCheckoutRequest,
    ) -> Result<PullCheckoutOutcome, EngineError> {
        let identity = self
            .repos
            .checkout_identity(Path::new(&request.cwd))
            .await?;
        if identity.id != request.checkout_id {
            return Err(other("the folder holds another checkout since you looked"));
        }
        if self.agent_active(&identity).await {
            return Err(other("an agent is active in this working tree"));
        }
        let _claim = InFlight::claim(&identity.id)?;
        let root = identity.root.clone();
        let branch = current_branch(&root)
            .await
            .ok_or_else(|| other("HEAD is detached, so there is no branch to pull into"))?;
        let upstream = upstream_ref(&root)
            .await
            .ok_or_else(|| other(format!("{branch} has no upstream branch to pull from")))?;
        let from = resolve(&root, &["rev-parse", "HEAD"])
            .await
            .ok_or_else(|| other("this branch has no commits yet"))?;
        let pulled = run(
            "git",
            &root,
            &["pull", "--ff-only", "--no-rebase", "--quiet"],
            None,
            PULL_TIMEOUT,
        )
        .await;
        // The pane shows the new tree at once, whatever came of it.
        self.diff_sync.refresh(&identity.id).await;
        let pulled = pulled?;
        if !pulled.success {
            return Err(pull_failure(&pulled, &branch, &upstream));
        }
        let to = resolve(&root, &["rev-parse", "HEAD"])
            .await
            .unwrap_or_else(|| from.clone());
        let commits = if to == from {
            0
        } else {
            count(&root, &to, &[&from]).await
        };
        Ok(PullCheckoutOutcome {
            branch,
            upstream,
            from,
            to,
            commits,
        })
    }
}

impl OwnedCommitContext {
    /// [`CommitContext::pull`] in its own task, awaited: a dropped call
    /// lets the pull finish rather than killing `git` mid-merge.
    pub async fn pull_in_task(
        self,
        request: PullCheckoutRequest,
    ) -> Result<PullCheckoutOutcome, EngineError> {
        tokio::spawn(async move { self.context().pull(&request).await })
            .await
            .map_err(|error| other(format!("pull task failed: {error}")))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_fetch_runs_once_per_interval_per_repository() {
        let now = Instant::now();
        assert!(claim_fetch("sync-test-a", now));
        assert!(!claim_fetch("sync-test-a", now));
        assert!(claim_fetch("sync-test-b", now));
        let later = now + Duration::from_secs(UPSTREAM_FETCH_INTERVAL_SECS);
        assert!(claim_fetch("sync-test-a", later));
    }

    #[test]
    fn a_diverged_branch_reads_as_a_sentence() {
        let output = Output {
            success: false,
            stdout: String::new(),
            stderr: "hint: Diverging branches can't be fast-forwarded\nfatal: Not possible to fast-forward, aborting.\n".into(),
        };
        let error = pull_failure(&output, "main", "origin/main").to_string();
        assert!(
            error.contains("main and origin/main have both moved on"),
            "{error}"
        );
    }
}
