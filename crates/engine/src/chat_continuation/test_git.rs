//! A project with a bare `origin`, for the tests here. No network.

use std::path::{Path, PathBuf};

pub fn output(cwd: &Path, args: &[&str]) -> std::process::Output {
    std::process::Command::new("git")
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(cwd)
        .env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "test@test")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "test@test")
        .output()
        .expect("git spawns")
}

pub fn git(cwd: &Path, args: &[&str]) -> String {
    let output = output(cwd, args);
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

pub struct Origin {
    pub bare: PathBuf,
    /// A clone with a pushed `main`: `README.md` and `app/main.rs`.
    pub project: PathBuf,
}

/// `path` as git spells it: a temp folder can be behind a link. On Windows
/// without the `\\?\` in front, which git doesn't write and can't clone from.
pub fn real(path: &Path) -> PathBuf {
    let path = std::fs::canonicalize(path).unwrap();
    match path.to_str().and_then(|path| path.strip_prefix(r"\\?\")) {
        Some(plain) if !plain.starts_with("UNC") => PathBuf::from(plain),
        _ => path,
    }
}

/// `<root>/origin.git` and `<root>/project`.
pub fn origin(root: &Path) -> Origin {
    let root = real(root);
    let bare = root.join("origin.git");
    std::fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "--bare", "-b", "main"]);
    git(
        &root,
        &["clone", "-q", "--", bare.to_str().unwrap(), "project"],
    );
    let project = root.join("project");
    std::fs::create_dir_all(project.join("app")).unwrap();
    std::fs::write(project.join("README.md"), "hello\n").unwrap();
    std::fs::write(project.join("app/main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(project.join(".gitignore"), ".env\nbuild/\n").unwrap();
    git(&project, &["add", "."]);
    git(&project, &["commit", "-qm", "first"]);
    git(&project, &["push", "-q", "-u", "origin", "main"]);
    Origin { bare, project }
}

impl Origin {
    /// Another clone, someone else's.
    pub fn clone_as(&self, name: &str) -> PathBuf {
        let root = self.bare.parent().unwrap();
        git(
            root,
            &["clone", "-q", "--", self.bare.to_str().unwrap(), name],
        );
        root.join(name)
    }
}

pub fn commit(cwd: &Path, file: &str, text: &str) -> String {
    std::fs::write(cwd.join(file), text).unwrap();
    git(cwd, &["add", "."]);
    git(cwd, &["commit", "-qm", file]);
    git(cwd, &["rev-parse", "HEAD"])
}

/// Every ref and what it points at, `HEAD` first.
pub fn refs(cwd: &Path) -> String {
    let head = output(cwd, &["symbolic-ref", "HEAD"]);
    format!(
        "{}{}",
        String::from_utf8_lossy(&head.stdout),
        git(
            cwd,
            &[
                "for-each-ref",
                "--format=%(refname) %(objectname) %(symref)"
            ]
        )
    )
}
