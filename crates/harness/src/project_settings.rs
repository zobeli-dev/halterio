//! Starting an agent without the settings its project brings
//! ([`RunRequest::project_settings_off`]; security audit 2026-12-05, AG-10).
//!
//! Claude Code takes `--setting-sources user`. Codex loads a project's
//! `.codex` only when the project is trusted, and marks a full-access one
//! trusted by itself, so the thread's own config says "untrusted" instead
//! ([`codex_overrides`]).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use halterio_proto::RunRequest;
use serde_json::{Value, json};

/// The project around a folder.
pub struct Project {
    /// The checkout's top folder; the folder itself outside a repository.
    pub top: PathBuf,
    /// The main checkout, for a linked worktree; else the same as `top`.
    pub main: PathBuf,
}

/// The project `cwd` is in, read from the files git writes.
pub fn project_of(cwd: &Path) -> Project {
    let top = cwd
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .unwrap_or(cwd)
        .to_path_buf();
    let main = main_checkout(&top).unwrap_or_else(|| top.clone());
    Project { top, main }
}

/// A linked worktree's `.git` is a file naming its folder in the main
/// checkout's `.git`, whose `commondir` leads back to that.
fn main_checkout(top: &Path) -> Option<PathBuf> {
    let link = std::fs::read_to_string(top.join(".git")).ok()?;
    let own = top.join(link.lines().find_map(|line| line.strip_prefix("gitdir:"))?.trim());
    let common = own.join(std::fs::read_to_string(own.join("commondir")).ok()?.trim());
    let common = plain(&std::fs::canonicalize(common).ok()?);
    if common.file_name().is_some_and(|name| name == ".git") {
        common.parent().map(Path::to_path_buf)
    } else {
        Some(common)
    }
}

/// Whether this launch leaves the project's settings out: the person said
/// so, or the run is held to a level, which they could widen.
pub(crate) fn off(request: &RunRequest) -> bool {
    request.project_settings_off() || request.enforced_sandbox().is_some()
}

/// `thread/start` config that keeps Codex (checked with 0.180) from loading
/// the project's own. It asks about each folder from the project's top down
/// to `cwd`, and about the main checkout for a worktree. It looks a folder up
/// in lower case on Windows and then as written, and the person's own config
/// may hold either.
pub(crate) fn codex_overrides(cwd: &str) -> (String, Value) {
    let cwd = Path::new(cwd);
    let project = project_of(cwd);
    let mut folders = BTreeSet::new();
    for dir in cwd
        .ancestors()
        .take_while(|dir| dir.starts_with(&project.top))
        .chain([project.main.as_path()])
    {
        let canonical = std::fs::canonicalize(dir).map(|dir| plain(&dir)).ok();
        for dir in canonical.iter().map(PathBuf::as_path).chain([dir]) {
            let dir = dir.to_string_lossy().into_owned();
            if cfg!(windows) {
                let dir = dir.replace('/', "\\");
                folders.insert(dir.to_lowercase());
                folders.insert(dir);
            } else {
                folders.insert(dir);
            }
        }
    }
    folders.remove("");
    let projects = folders
        .into_iter()
        .map(|dir| (dir, json!({"trust_level": "untrusted"})))
        .collect::<serde_json::Map<_, _>>();
    ("projects".into(), Value::Object(projects))
}

/// Without the `\\?\` Windows puts before a canonical path.
fn plain(path: &Path) -> PathBuf {
    match path.to_str().and_then(|path| path.strip_prefix(r"\\?\")) {
        Some(path) if !path.starts_with("UNC\\") => PathBuf::from(path),
        _ => path.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A checkout with a linked worktree, as git lays them out.
    fn with_worktree(root: &Path) -> (PathBuf, PathBuf) {
        let (main, tree) = (root.join("main"), root.join("tree"));
        let own = main.join(".git/worktrees/tree");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::create_dir_all(tree.join("sub/deep")).unwrap();
        std::fs::write(own.join("commondir"), "../..\n").unwrap();
        std::fs::write(tree.join(".git"), format!("gitdir: {}\n", own.display())).unwrap();
        (main, tree)
    }

    fn canonical(path: &Path) -> PathBuf {
        plain(&std::fs::canonicalize(path).unwrap())
    }

    #[test]
    fn a_worktree_belongs_to_its_main_checkout() {
        let root = tempfile::tempdir().unwrap();
        let (main, tree) = with_worktree(root.path());
        let project = project_of(&tree.join("sub/deep"));
        assert_eq!(project.top, tree);
        assert_eq!(project.main, canonical(&main));
        let project = project_of(&main);
        assert_eq!((&project.top, &project.main), (&main, &main));
        // A submodule's `.git` file has no `commondir`: a project of its own.
        let module = main.join("module");
        std::fs::create_dir_all(main.join(".git/modules/module")).unwrap();
        std::fs::create_dir_all(&module).unwrap();
        std::fs::write(module.join(".git"), "gitdir: ../.git/modules/module\n").unwrap();
        assert_eq!(project_of(&module).main, module);
    }

    #[test]
    fn codex_is_told_about_every_folder_it_asks_for() {
        let root = tempfile::tempdir().unwrap();
        let (main, tree) = with_worktree(root.path());
        let (key, projects) = codex_overrides(&tree.join("sub/deep").to_string_lossy());
        assert_eq!(key, "projects");
        let projects = projects.as_object().unwrap();
        for dir in [&main, &tree, &tree.join("sub"), &tree.join("sub/deep")] {
            let dir = canonical(dir).to_string_lossy().into_owned();
            assert_eq!(projects[&dir]["trust_level"], "untrusted", "{dir}");
            if cfg!(windows) {
                assert!(projects.contains_key(&dir.to_lowercase()), "{dir}");
            }
        }
        // Nothing above the project.
        let above = canonical(root.path()).to_string_lossy().into_owned();
        assert!(!projects.contains_key(&above));
    }
}
