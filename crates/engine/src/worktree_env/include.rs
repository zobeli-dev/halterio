//! `.worktreeinclude` (IM17): copy the files the project names (such as
//! `.env`) from its own checkout into a new worktree, before the setup Action
//! runs. Same file name and meaning as Claude Code's desktop app.
//!
//! Git does the matching: `git ls-files --others --ignored
//! --exclude-from=.worktreeinclude` lists the files Git doesn't track that the
//! file's gitignore-style patterns match, so a tracked file is never a
//! candidate. Then, for each one:
//!
//! - a symlink in the checkout is skipped, never followed;
//! - nothing in the worktree is overwritten, and no folder on the way to it
//!   may be a symlink (it could lead outside);
//! - a file over 10 MB is skipped, and the copy stops at 100 MB or 1,000
//!   files (`halterio_proto::worktree_env`);
//! - every skip is reported.

use std::io::{Read, Write};
use std::path::{Component, Path};
use std::time::Duration;

use halterio_proto::worktree_env::{
    IncludeSkip, IncludeSkipReason, MAX_INCLUDE_FILE_BYTES, MAX_INCLUDE_FILES,
    MAX_INCLUDE_TOTAL_BYTES, MAX_REPORTED_PATHS, WORKTREE_INCLUDE_FILE, WorktreeIncludeReport,
};

/// `.worktreeinclude` itself is small; a bigger one isn't read.
const MAX_INCLUDE_LIST_BYTES: u64 = 64 * 1024;
const LIST_TIMEOUT: Duration = Duration::from_secs(60);

/// Whether `checkout` has a `.worktreeinclude`.
pub fn exists(checkout: &Path) -> bool {
    std::fs::symlink_metadata(checkout.join(WORKTREE_INCLUDE_FILE)).is_ok_and(|m| m.is_file())
}

/// Copy what `source`'s `.worktreeinclude` names into `worktree`. `None`
/// when there's no such file or it matches nothing.
pub async fn copy_into(source: &Path, worktree: &Path) -> Option<WorktreeIncludeReport> {
    let list = source.join(WORKTREE_INCLUDE_FILE);
    let meta = std::fs::symlink_metadata(&list).ok()?;
    if !meta.is_file() {
        return Some(failed(".worktreeinclude isn’t a regular file"));
    }
    if meta.len() > MAX_INCLUDE_LIST_BYTES {
        return Some(failed("it’s over 64 KB"));
    }
    let candidates = match list_candidates(source, &list).await {
        Ok(candidates) => candidates,
        Err(error) => {
            tracing::warn!(source = %source.display(), %error, ".worktreeinclude listing failed");
            return Some(failed(&error));
        }
    };
    if candidates.is_empty() {
        return None;
    }
    let source = source.to_path_buf();
    let worktree = worktree.to_path_buf();
    let report =
        tokio::task::spawn_blocking(move || copy_candidates(&source, &worktree, candidates))
            .await
            .unwrap_or_else(|_| failed("the copy stopped"));
    (!report.is_empty()).then_some(report)
}

fn failed(error: &str) -> WorktreeIncludeReport {
    WorktreeIncludeReport {
        error: Some(error.to_string()),
        ..Default::default()
    }
}

/// Untracked files the patterns match, relative, sorted.
pub(crate) async fn list_candidates(source: &Path, list: &Path) -> Result<Vec<String>, String> {
    let mut cmd = tokio::process::Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.as_std_mut().creation_flags(0x08000000);
        cmd.args(["-c", "core.longpaths=true"]);
    }
    cmd.current_dir(source)
        .args(["ls-files", "--others", "--ignored", "-z", "--exclude-from"])
        .arg(list)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(LIST_TIMEOUT, cmd.output())
        .await
        .map_err(|_| "listing the files took over a minute".to_string())?
        .map_err(|err| format!("git didn’t start: {err}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    let mut paths: Vec<String> = output
        .stdout
        .split(|b| *b == 0)
        .filter(|entry| !entry.is_empty() && !entry.ends_with(b"/"))
        .filter_map(|entry| std::str::from_utf8(entry).ok().map(str::to_string))
        .collect();
    paths.sort();
    paths.dedup();
    Ok(paths)
}

fn copy_candidates(source: &Path, worktree: &Path, paths: Vec<String>) -> WorktreeIncludeReport {
    let mut report = WorktreeIncludeReport::default();
    let source_root = std::fs::canonicalize(source).unwrap_or_else(|_| source.to_path_buf());
    let mut total: u64 = 0;
    for rel in paths {
        // `.worktreeinclude` names itself only if it's untracked; it's fine
        // to copy then, like any other match.
        let outcome = copy_one(&source_root, worktree, &rel, total, report.copied_count);
        match outcome {
            Ok(bytes) => {
                total += bytes;
                report.copied_count += 1;
                report.copied_bytes += bytes;
                if report.copied.len() < MAX_REPORTED_PATHS {
                    report.copied.push(rel);
                }
            }
            Err(reason) => {
                report.skipped_count += 1;
                if report.skipped.len() < MAX_REPORTED_PATHS {
                    report.skipped.push(IncludeSkip { path: rel, reason });
                }
            }
        }
    }
    report
}

fn copy_one(
    source_root: &Path,
    worktree: &Path,
    rel: &str,
    total: u64,
    copied: usize,
) -> Result<u64, IncludeSkipReason> {
    let rel_path = Path::new(rel);
    if rel_path
        .components()
        .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err(IncludeSkipReason::Outside);
    }
    let src = source_root.join(rel_path);
    let meta = std::fs::symlink_metadata(&src).map_err(|_| IncludeSkipReason::Failed)?;
    if meta.file_type().is_symlink() {
        return Err(IncludeSkipReason::Symlink);
    }
    if !meta.is_file() {
        return Err(IncludeSkipReason::NotAFile);
    }
    // A folder on the way that became a symlink since Git listed it.
    match src.parent().map(std::fs::canonicalize) {
        Some(Ok(parent)) if parent.starts_with(source_root) => {}
        _ => return Err(IncludeSkipReason::Symlink),
    }
    if meta.len() > MAX_INCLUDE_FILE_BYTES {
        return Err(IncludeSkipReason::TooLarge);
    }
    if copied >= MAX_INCLUDE_FILES || total + meta.len() > MAX_INCLUDE_TOTAL_BYTES {
        return Err(IncludeSkipReason::OverLimit);
    }
    let dst = worktree.join(rel_path);
    if std::fs::symlink_metadata(&dst).is_ok() {
        return Err(IncludeSkipReason::Exists);
    }
    if let Some(parent) = rel_path.parent() {
        make_dirs_inside(worktree, parent)?;
    }
    copy_file(&src, &dst, &meta)
}

/// Create `rel`'s folders under `root` one at a time, refusing any that
/// exists as something other than a real folder.
pub(crate) fn make_dirs_inside(root: &Path, rel: &Path) -> Result<(), IncludeSkipReason> {
    let mut at = root.to_path_buf();
    for component in rel.components() {
        at.push(component);
        match std::fs::symlink_metadata(&at) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Err(IncludeSkipReason::Outside),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir(&at).map_err(|_| IncludeSkipReason::Failed)?;
            }
            Err(_) => return Err(IncludeSkipReason::Failed),
        }
    }
    Ok(())
}

fn copy_file(src: &Path, dst: &Path, meta: &std::fs::Metadata) -> Result<u64, IncludeSkipReason> {
    let mut read = std::fs::OpenOptions::new();
    read.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        read.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    let input = read.open(src).map_err(|_| IncludeSkipReason::Failed)?;
    match input.metadata() {
        Ok(opened) if opened.is_file() => {}
        _ => return Err(IncludeSkipReason::NotAFile),
    }
    let mut write = std::fs::OpenOptions::new();
    // `create_new` never replaces what's there, and refuses a symlink.
    write.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        write.mode(meta.permissions().mode() & 0o777);
    }
    #[cfg(not(unix))]
    let _ = meta;
    let mut output = match write.open(dst) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(IncludeSkipReason::Exists);
        }
        Err(_) => return Err(IncludeSkipReason::Failed),
    };
    let result = (|| -> std::io::Result<u64> {
        let mut limited = input.take(MAX_INCLUDE_FILE_BYTES + 1);
        let mut buf = vec![0u8; 64 * 1024];
        let mut written = 0u64;
        loop {
            let n = limited.read(&mut buf)?;
            if n == 0 {
                break;
            }
            written += n as u64;
            if written > MAX_INCLUDE_FILE_BYTES {
                return Err(std::io::Error::other("grew past the limit"));
            }
            output.write_all(&buf[..n])?;
        }
        output.flush()?;
        Ok(written)
    })();
    match result {
        Ok(written) => Ok(written),
        Err(_) => {
            drop(output);
            let _ = std::fs::remove_file(dst);
            Err(IncludeSkipReason::Failed)
        }
    }
}

/// Write a `.worktreeinclude` holding `.env*` when `checkout` has none.
/// Never replaces one.
pub fn create_default(checkout: &Path) -> Result<(), String> {
    let path = checkout.join(WORKTREE_INCLUDE_FILE);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|err| match err.kind() {
            std::io::ErrorKind::AlreadyExists => {
                "The project already has a .worktreeinclude".to_string()
            }
            _ => format!("Couldn’t write .worktreeinclude: {err}"),
        })?;
    file.write_all(halterio_proto::worktree_env::WORKTREE_INCLUDE_TEMPLATE.as_bytes())
        .map_err(|err| format!("Couldn’t write .worktreeinclude: {err}"))
}
