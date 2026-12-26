//! Variables per project (IM17): name and value pairs set for the agent
//! turns, terminals and Actions of a project on this device.
//!
//! Stored like project Actions, outside the synced registry, in the profile's
//! `project-variables.json`, which only the user can read (0600 on Unix; the
//! per-user ACL of the data folder on Windows). A value leaves this file only
//! for a process this engine starts, and for `RevealProjectVariable`, which
//! only this device's own app may call.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use halterio_proto::worktree_env::{
    MAX_PROJECT_VARIABLES, ProjectVariable, check_variable_name, check_variable_value,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::EngineError;

const STORE_FILE: &str = "project-variables.json";
const STORE_VERSION: u32 = 1;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VariablesFile {
    version: u32,
    #[serde(default)]
    projects: BTreeMap<String, StoredProject>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredProject {
    project_root: String,
    #[serde(default)]
    variables: BTreeMap<String, String>,
}

struct Inner {
    path: PathBuf,
    state: Mutex<VariablesFile>,
}

/// This profile's project variables.
#[derive(Clone)]
pub struct ProjectVariables {
    inner: Arc<Inner>,
}

impl ProjectVariables {
    pub fn open(profile_store_root: &Path) -> Result<Self, EngineError> {
        std::fs::create_dir_all(profile_store_root)?;
        let path = profile_store_root.join(STORE_FILE);
        let state = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<VariablesFile>(&bytes) {
                Ok(file) if file.version == STORE_VERSION => file,
                Ok(_) | Err(_) => {
                    // Never log the parse error: serde quotes the input.
                    tracing::warn!(path = %path.display(), "unreadable project variables; starting empty");
                    empty()
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => empty(),
            Err(err) => return Err(err.into()),
        };
        Ok(Self {
            inner: Arc::new(Inner {
                path,
                state: Mutex::new(state),
            }),
        })
    }

    /// The project's variable names, sorted.
    pub fn names(&self, space_id: &str) -> Vec<String> {
        lock(&self.inner.state)
            .projects
            .get(space_id)
            .map(|project| project.variables.keys().cloned().collect())
            .unwrap_or_default()
    }

    pub fn value(&self, space_id: &str, name: &str) -> Option<String> {
        lock(&self.inner.state)
            .projects
            .get(space_id)?
            .variables
            .get(name)
            .cloned()
    }

    /// Set and remove in one write; returns the names after. Nothing changes
    /// when one pair is invalid.
    pub fn apply(
        &self,
        space_id: &str,
        project_root: &Path,
        set: Vec<ProjectVariable>,
        remove: Vec<String>,
    ) -> Result<Vec<String>, EngineError> {
        for variable in &set {
            check_variable_name(&variable.name).map_err(EngineError::Other)?;
            check_variable_value(&variable.value).map_err(EngineError::Other)?;
        }
        let mut state = lock(&self.inner.state);
        let mut next = state.clone();
        let project = next
            .projects
            .entry(space_id.to_string())
            .or_insert_with(|| StoredProject {
                project_root: String::new(),
                variables: BTreeMap::new(),
            });
        // The project's folder may have moved; its variables go with it.
        project.project_root = project_root.to_string_lossy().into_owned();
        for name in &remove {
            project.variables.remove(name);
        }
        for variable in set {
            project.variables.insert(variable.name, variable.value);
        }
        if project.variables.len() > MAX_PROJECT_VARIABLES {
            return Err(EngineError::Other(format!(
                "A project can have at most {MAX_PROJECT_VARIABLES} variables"
            )));
        }
        let names = project.variables.keys().cloned().collect();
        if project.variables.is_empty() {
            next.projects.remove(space_id);
        }
        persist(&self.inner.path, &next)?;
        *state = next;
        Ok(names)
    }

    /// The variables for a process that starts in `cwd`: those of the
    /// project whose checkout holds `cwd`, or whose repository `cwd` is a
    /// linked worktree of. The innermost project wins. Empty for anything
    /// else.
    pub fn for_cwd(&self, cwd: &Path) -> BTreeMap<String, String> {
        if cwd.as_os_str().is_empty() {
            return BTreeMap::new();
        }
        let projects: Vec<(String, BTreeMap<String, String>)> = {
            let state = lock(&self.inner.state);
            if state.projects.is_empty() {
                return BTreeMap::new();
            }
            state
                .projects
                .values()
                .map(|p| (p.project_root.clone(), p.variables.clone()))
                .collect()
        };
        let cwd = canonical(cwd);
        let main = main_checkout_of(&cwd);
        projects
            .into_iter()
            .filter_map(|(root, variables)| {
                let root = canonical(Path::new(&root));
                let holds = cwd.starts_with(&root)
                    || main.as_ref().is_some_and(|main| main.starts_with(&root));
                holds.then(|| (root.components().count(), variables))
            })
            .max_by_key(|(depth, _)| *depth)
            .map(|(_, variables)| variables)
            .unwrap_or_default()
    }
}

/// The repository a linked worktree belongs to, for `cwd` anywhere inside
/// one.
fn main_checkout_of(cwd: &Path) -> Option<PathBuf> {
    for dir in cwd.ancestors() {
        let git = dir.join(".git");
        match std::fs::symlink_metadata(&git) {
            Ok(meta) if meta.is_file() => {
                return crate::workspace_host::linked_worktree_root(dir)
                    .map(|root| canonical(Path::new(&root)));
            }
            Ok(_) => return None,
            Err(_) => continue,
        }
    }
    None
}

fn canonical(path: &Path) -> PathBuf {
    dunce_canonical(path).unwrap_or_else(|| path.to_path_buf())
}

/// `canonicalize` without Windows' `\\?\` prefix, so stored roots and cwds
/// compare.
fn dunce_canonical(path: &Path) -> Option<PathBuf> {
    let path = std::fs::canonicalize(path).ok()?;
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\")
            && !rest.starts_with("UNC\\")
        {
            return Some(PathBuf::from(rest));
        }
    }
    Some(path)
}

fn empty() -> VariablesFile {
    VariablesFile {
        version: STORE_VERSION,
        projects: BTreeMap::new(),
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Write the file whole through an owner-only temp file, then rename.
fn persist(path: &Path, file: &VariablesFile) -> Result<(), EngineError> {
    let mut bytes = serde_json::to_vec_pretty(file)
        .map_err(|err| EngineError::Other(format!("serialize project variables: {err}")))?;
    bytes.push(b'\n');
    let parent = path
        .parent()
        .ok_or_else(|| EngineError::Other("Project variables have no folder".into()))?;
    std::fs::create_dir_all(parent)?;
    let temp_path = parent.join(format!(".{STORE_FILE}.tmp-{}", Uuid::new_v4()));
    let result = (|| -> Result<(), EngineError> {
        let mut options = std::fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut temp = options.open(&temp_path)?;
        temp.write_all(&bytes)?;
        temp.sync_all()?;
        std::fs::rename(&temp_path, path)?;
        // An older file made with a wider mode gets narrowed too.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp_path);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn var(name: &str, value: &str) -> ProjectVariable {
        ProjectVariable {
            name: name.into(),
            value: value.into(),
        }
    }

    #[test]
    fn round_trips_through_an_owner_only_file() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        let store = ProjectVariables::open(&temp.path().join("profile")).unwrap();
        let names = store
            .apply("s", &project, vec![var("B", "2"), var("A", "1")], vec![])
            .unwrap();
        assert_eq!(names, vec!["A", "B"]);

        let reopened = ProjectVariables::open(&temp.path().join("profile")).unwrap();
        assert_eq!(reopened.value("s", "A").as_deref(), Some("1"));
        let names = reopened
            .apply("s", &project, vec![var("A", "one")], vec!["B".into()])
            .unwrap();
        assert_eq!(names, vec!["A"]);
        assert_eq!(reopened.value("s", "A").as_deref(), Some("one"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(temp.path().join("profile").join(STORE_FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn an_invalid_pair_changes_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let store = ProjectVariables::open(temp.path()).unwrap();
        store
            .apply("s", temp.path(), vec![var("A", "1")], vec![])
            .unwrap();
        let err = store
            .apply(
                "s",
                temp.path(),
                vec![var("B", "2"), var("PATH", "/x")],
                vec![],
            )
            .unwrap_err();
        assert!(err.to_string().contains("PATH"));
        assert_eq!(store.names("s"), vec!["A"]);
    }

    #[test]
    fn a_cwd_finds_its_project_and_worktrees_of_it() {
        let temp = tempfile::tempdir().unwrap();
        let outer = temp.path().join("outer");
        let inner = outer.join("inner");
        std::fs::create_dir_all(inner.join("src")).unwrap();
        let store = ProjectVariables::open(&temp.path().join("profile")).unwrap();
        store
            .apply("outer", &outer, vec![var("WHO", "outer")], vec![])
            .unwrap();
        store
            .apply("inner", &inner, vec![var("WHO", "inner")], vec![])
            .unwrap();
        assert_eq!(store.for_cwd(&inner.join("src"))["WHO"], "inner");
        assert_eq!(store.for_cwd(&outer)["WHO"], "outer");
        assert!(store.for_cwd(temp.path()).is_empty());
        assert!(store.for_cwd(Path::new("")).is_empty());

        // A linked worktree elsewhere: its `.git` file points into the
        // project's `.git/worktrees`.
        let gitdir = inner.join(".git").join("worktrees").join("wt");
        std::fs::create_dir_all(&gitdir).unwrap();
        let worktree = temp.path().join("worktrees").join("wt");
        std::fs::create_dir_all(worktree.join("deep")).unwrap();
        std::fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", gitdir.display()),
        )
        .unwrap();
        assert_eq!(store.for_cwd(&worktree.join("deep"))["WHO"], "inner");
    }
}
