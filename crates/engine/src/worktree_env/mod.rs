//! Worktree environment (IM17, docs/design/worktree-environment.md).
//!
//! - [`include`]: `.worktreeinclude`, copied into each new worktree.
//! - [`variables`]: variables per project, for agent turns, terminals and
//!   Actions on this device.
//! - [`teardown`]: the Action that runs before a worktree is removed.
//!
//! [`WorktreeEnv`] ties them to the rest of the engine through three hooks:
//! [`crate::Repos`] calls [`WorktreeHooks`] when it creates or removes a
//! worktree (every path does: a run's worktree, `CreateWorktree`, forks,
//! automations, `archive_chat`'s removal), and the harness registry and
//! [`crate::Terminals`] ask [`WorktreeEnv::environment_for`] for a cwd's
//! variables.

pub mod include;
pub mod teardown;
pub mod variables;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use halterio_proto::worktree_env::{
    TEARDOWN_TIMEOUT_SECS, WorktreeIncludeReport, WorktreeTeardownReport,
};

use crate::project_actions::ProjectActionsStore;
pub use variables::ProjectVariables;

/// What [`crate::Repos`] calls around a worktree's life.
#[async_trait::async_trait]
pub trait WorktreeHooks: Send + Sync {
    /// `worktree` was just checked out from `repo`; before anything runs in it.
    async fn created(&self, repo: &Path, worktree: &Path);
    /// `worktree` of `repo` is about to be removed.
    async fn removing(&self, repo: &Path, worktree: &Path) -> Option<WorktreeTeardownReport>;
    /// What [`Self::created`] copied into `worktree`, once.
    fn take_include_report(&self, worktree: &Path) -> Option<WorktreeIncludeReport>;
}

/// Where a process's project variables come from, by its cwd.
pub type EnvironmentSource = Arc<dyn Fn(&Path) -> BTreeMap<String, String> + Send + Sync>;

/// Reports nobody took (an automation's worktree) go after this.
const REPORT_TTL: Duration = Duration::from_secs(10 * 60);

struct Inner {
    variables: ProjectVariables,
    actions: ProjectActionsStore,
    reports: Mutex<HashMap<PathBuf, (Instant, WorktreeIncludeReport)>>,
    teardown_timeout: Mutex<Duration>,
}

#[derive(Clone)]
pub struct WorktreeEnv {
    inner: Arc<Inner>,
}

impl WorktreeEnv {
    pub fn new(variables: ProjectVariables, actions: ProjectActionsStore) -> Self {
        Self {
            inner: Arc::new(Inner {
                variables,
                actions,
                reports: Mutex::new(HashMap::new()),
                teardown_timeout: Mutex::new(Duration::from_secs(TEARDOWN_TIMEOUT_SECS)),
            }),
        }
    }

    pub fn variables(&self) -> &ProjectVariables {
        &self.inner.variables
    }

    /// The project variables for a process starting in `cwd`.
    pub fn environment_for(&self, cwd: &Path) -> BTreeMap<String, String> {
        self.inner.variables.for_cwd(cwd)
    }

    /// The source the registry and terminals hold.
    pub fn environment_source(&self) -> EnvironmentSource {
        let variables = self.inner.variables.clone();
        Arc::new(move |cwd: &Path| variables.for_cwd(cwd))
    }

    /// Tests: a shorter limit for the teardown Action.
    pub fn set_teardown_timeout(&self, timeout: Duration) {
        *self
            .inner
            .teardown_timeout
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = timeout;
    }

    fn timeout(&self) -> Duration {
        *self
            .inner
            .teardown_timeout
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

fn key(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

#[async_trait::async_trait]
impl WorktreeHooks for WorktreeEnv {
    async fn created(&self, repo: &Path, worktree: &Path) {
        let Some(report) = include::copy_into(repo, worktree).await else {
            return;
        };
        tracing::info!(
            worktree = %worktree.display(),
            copied = report.copied_count,
            skipped = report.skipped_count,
            ".worktreeinclude copied into a new worktree"
        );
        let mut reports = self
            .inner
            .reports
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        reports.retain(|_, (at, _)| at.elapsed() < REPORT_TTL);
        reports.insert(key(worktree), (Instant::now(), report));
    }

    async fn removing(&self, repo: &Path, worktree: &Path) -> Option<WorktreeTeardownReport> {
        // Never for the project's own checkout, only a linked worktree of it.
        let (repo_key, worktree_key) = (key(repo), key(worktree));
        if repo_key == worktree_key
            || crate::workspace_host::linked_worktree_root(worktree).is_none()
        {
            return None;
        }
        let action = self.inner.actions.teardown_action_for_root(&repo_key)?;
        let mut environment = self.environment_for(worktree);
        environment.insert(
            "HALTERIO_PROJECT_ROOT".into(),
            repo_key.to_string_lossy().into_owned(),
        );
        environment.insert(
            "HALTERIO_WORKTREE_PATH".into(),
            worktree_key.to_string_lossy().into_owned(),
        );
        let report = teardown::run(&action, &worktree_key, &environment, self.timeout()).await;
        tracing::info!(
            action = %report.action_name,
            worktree = %worktree.display(),
            ok = report.ok,
            "ran the worktree teardown Action"
        );
        Some(report)
    }

    fn take_include_report(&self, worktree: &Path) -> Option<WorktreeIncludeReport> {
        self.inner
            .reports
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&key(worktree))
            .map(|(_, report)| report)
    }
}

#[cfg(test)]
mod tests;
