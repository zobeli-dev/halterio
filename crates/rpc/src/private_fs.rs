//! Owner-only files and folders for Halterio's data folder.
//!
//! The data folder (`~/.halterio`, `%LOCALAPPDATA%\Halterio`) holds
//! transcripts, the search index, logs, worktrees and secrets. On macOS and
//! Linux it is created 0700 and tightened back to 0700 at every engine start,
//! so other OS users can't list or read anything under it whatever the mode of
//! a file inside. Secrets are additionally written 0600 through
//! [`write_private_atomic`].
//!
//! Windows has access lists instead of mode bits: files and folders inherit
//! the data folder's, which is made the user's own at every engine start when
//! it isn't (`private_fs/windows.rs`). The other helpers only create and write
//! there.

use std::io::{self, Write};
use std::path::Path;

#[cfg(windows)]
mod windows;

/// Owner-only folder mode.
pub const PRIVATE_DIR_MODE: u32 = 0o700;
/// Owner-only file mode.
pub const PRIVATE_FILE_MODE: u32 = 0o600;

/// Create `dir` and any missing parents; folders this call creates are 0700
/// on Unix (existing ones keep their mode).
pub fn create_private_dir_all(dir: &Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(PRIVATE_DIR_MODE);
    }
    builder.create(dir)
}

/// The data folder: create it 0700 and take other accounts' access off an
/// existing one (on Unix the folder itself, which protects its children; on
/// Windows its children inherit the change).
/// A folder someone else owns can't be changed: that is logged, not fatal.
pub fn secure_data_dir(dir: &Path) -> io::Result<()> {
    create_private_dir_all(dir)?;
    restrict_dir(dir);
    Ok(())
}

/// Take other accounts' access off an existing folder. Never fails: a folder
/// the user doesn't own, a read-only volume or one without permissions keeps
/// what it has and a warning is logged.
pub fn restrict_dir(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let Ok(meta) = std::fs::metadata(dir) else {
            return;
        };
        if !meta.is_dir() || meta.permissions().mode() & 0o077 == 0 {
            return;
        }
        let mode = meta.permissions().mode() & 0o7700 | PRIVATE_DIR_MODE;
        if let Err(error) = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)) {
            tracing::warn!(dir = %dir.display(), %error,
                "couldn’t make the folder owner-only");
        }
    }
    #[cfg(windows)]
    match windows::restrict_dir(dir) {
        Ok(true) => tracing::info!(dir = %dir.display(),
            "other accounts could open this folder; it is now the user’s own"),
        Ok(false) => {}
        Err(error) => tracing::warn!(dir = %dir.display(), %error,
            "couldn’t make the folder the user’s own"),
    }
}

/// Make an existing file owner-only (0600) on Unix; a missing file is fine.
/// For files another library creates (SQLite databases), called right after
/// it opens them.
pub fn restrict_file(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = match std::fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(err),
        };
        if meta.is_file() && meta.permissions().mode() & 0o077 != 0 {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(PRIVATE_FILE_MODE))?;
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// A SQLite database and its `-wal`, `-shm` and `-journal` files, owner-only.
/// SQLite creates the side files with the main file's mode, so once the main
/// file is 0600 new ones follow; this also fixes ones an older release left.
/// Best effort: a failure is logged, never fatal.
pub fn restrict_sqlite_files(db: &Path) {
    let mut paths = vec![db.to_path_buf()];
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut side = db.as_os_str().to_owned();
        side.push(suffix);
        paths.push(side.into());
    }
    for path in paths {
        if let Err(error) = restrict_file(&path) {
            tracing::warn!(path = %path.display(), %error, "couldn’t make the file owner-only");
        }
    }
}

/// Open options for a file this process appends to or creates fresh, owner
/// only on Unix (a new file is 0600; an existing one keeps its mode).
pub fn private_open_options() -> std::fs::OpenOptions {
    #[allow(unused_mut)]
    let mut options = std::fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(PRIVATE_FILE_MODE);
    }
    options
}

/// Atomically replace `path` with `bytes`, owner-only: a uniquely named
/// sibling is created exclusively (`O_EXCL` never follows a planted symlink)
/// with mode 0600, written and fsynced, renamed over the target (which
/// replaces a symlink there instead of writing through it), and on Unix the
/// folder is fsynced so the rename survives a crash. A reader sees the old
/// content or the new, never a torn or truncated file.
pub fn write_private_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let suffix = crate::ipc_auth::generate_token()?;
    let tmp = dir.join(format!(".{name}.{}.tmp", &suffix[..16]));
    let written = write_exclusive(&tmp, bytes).and_then(|()| rename_retrying(&tmp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written?;
    // The file is in place; a folder that can't be fsynced (some network
    // and FUSE filesystems refuse) doesn't undo that (review F2-17).
    if let Err(err) = sync_dir(dir) {
        tracing::warn!(dir = %dir.display(), error = %err, "private_fs: folder fsync failed");
    }
    Ok(())
}

/// `rename`, tried a few times on Windows, where a reader holding the
/// target open (an antivirus scan, another Halterio process) makes it fail
/// for a moment with a sharing violation (review F2-17).
fn rename_retrying(from: &Path, to: &Path) -> io::Result<()> {
    let attempts = if cfg!(windows) { 5 } else { 1 };
    let mut last = None;
    for attempt in 0..attempts {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(err) => last = Some(err),
        }
        if attempt + 1 < attempts {
            std::thread::sleep(std::time::Duration::from_millis(50 << attempt));
        }
    }
    Err(last.unwrap_or_else(|| io::Error::other("rename failed")))
}

/// Create `path` (which must not exist) owner-only and durably write `bytes`.
fn write_exclusive(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = private_open_options();
    options.write(true).create_new(true);
    let mut file = options.open(path)?;
    #[cfg(unix)]
    {
        // umask can only clear bits, but be explicit about the contract.
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(PRIVATE_FILE_MODE))?;
    }
    file.write_all(bytes)?;
    file.sync_all()
}

/// fsync a folder so a rename inside it is durable (Unix). Windows can't open
/// a folder as a file; `MoveFileEx` there is already as durable as it gets.
pub fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        std::fs::File::open(dir)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

/// Read a private file without following a symlink at `path` (Unix
/// `O_NOFOLLOW`): a link planted where a secret belongs reads as an error,
/// never as someone else's content.
pub fn read_private(path: &Path) -> io::Result<Vec<u8>> {
    use std::io::Read;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(path)?;
    let mut out = Vec::new();
    file.read_to_end(&mut out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[cfg(unix)]
    #[test]
    fn data_dir_is_created_and_tightened_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let fresh = root.path().join("a/b/data");
        secure_data_dir(&fresh).unwrap();
        assert_eq!(mode(&fresh), 0o700);
        assert_eq!(mode(&root.path().join("a/b")), 0o700, "parents it creates too");

        let existing = root.path().join("old");
        std::fs::create_dir(&existing).unwrap();
        std::fs::set_permissions(&existing, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(existing.join("docs.sqlite3"), "x").unwrap();
        secure_data_dir(&existing).unwrap();
        assert_eq!(mode(&existing), 0o700, "an existing 0755 folder is tightened");
    }

    #[cfg(unix)]
    #[test]
    fn restrict_file_takes_group_and_other_off() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("docs.sqlite3");
        std::fs::write(&db, "x").unwrap();
        std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o644)).unwrap();
        restrict_file(&db).unwrap();
        assert_eq!(mode(&db), 0o600);
        restrict_file(&dir.path().join("missing")).unwrap();

        let wal = dir.path().join("docs.sqlite3-wal");
        std::fs::write(&wal, "x").unwrap();
        std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::set_permissions(&wal, std::fs::Permissions::from_mode(0o664)).unwrap();
        restrict_sqlite_files(&db);
        assert_eq!(mode(&db), 0o600);
        assert_eq!(mode(&wal), 0o600);
    }

    #[test]
    fn atomic_write_replaces_and_leaves_no_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        std::fs::write(&path, "old content that is longer").unwrap();
        write_private_atomic(&path, b"new").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        #[cfg(unix)]
        assert_eq!(mode(&path), 0o600);
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names, vec!["session.json".to_string()]);
    }

    #[cfg(unix)]
    #[test]
    fn atomic_write_replaces_a_planted_symlink_and_read_refuses_one() {
        let dir = tempfile::tempdir().unwrap();
        let victim = dir.path().join("victim");
        std::fs::write(&victim, "untouched").unwrap();
        let path = dir.path().join("session.json");
        std::os::unix::fs::symlink(&victim, &path).unwrap();
        assert!(read_private(&path).is_err(), "a symlink is never read through");
        write_private_atomic(&path, b"secret").unwrap();
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "untouched");
        assert!(!std::fs::symlink_metadata(&path).unwrap().file_type().is_symlink());
        assert_eq!(read_private(&path).unwrap(), b"secret");
    }

    #[cfg(unix)]
    #[test]
    fn private_open_options_create_owner_only_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("halterio-app.log");
        private_open_options()
            .create(true)
            .append(true)
            .open(&path)
            .unwrap();
        assert_eq!(mode(&path), 0o600);
    }
}
