//! Swap a staged executable over an installed one.
//!
//! The copy is verified before the installed file is touched. The running
//! image is renamed aside, and renamed back if putting the new image in its
//! place fails, so a failed swap does not leave the installation missing.
//!
//! On Windows, [`std::fs::rename`] is `MoveFileExW` with
//! `MOVEFILE_REPLACE_EXISTING`. Replacing `halterio.exe.old` returns
//! `ERROR_ACCESS_DENIED` (os error 5) when that file is still mapped as a
//! running image: replacing it has to delete it, and a mapped image cannot be
//! deleted. The background engine (`halterio.exe engine`, the same file — the
//! Windows package has no separate engine executable) is not stopped before a
//! swap. It keeps running from whichever name the image was renamed to until
//! it restarts on its own. The next update therefore removes `halterio.exe.old`
//! only when that succeeds, and otherwise moves the running image to
//! `halterio.exe.old-<n>`, leaving the mapped file alone.
//!
//! A short retry covers a scanner that holds the file for a moment
//! (`ERROR_ACCESS_DENIED` / `ERROR_SHARING_VIOLATION`). A denial that survives
//! that, and a backup name that is not itself locked, is a permission problem:
//! the directory accepted the staged copy, but this file cannot be renamed.
//! The error text says to restart the PC or end `halterio.exe`, then rerun
//! the per-user installer. Quitting the desktop does not stop the background
//! engine.
//!
//! [`SwapFs`] is the seam tests use to simulate a locked backup and a denied
//! rename without a Windows process.

// The swap is called from the Windows updater. Non-Windows builds keep it so
// the tests run here; nothing else in those builds references it.
#![cfg_attr(not(any(windows, test)), allow(dead_code))]

use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, ensure};
use sha2::{Digest, Sha256};

/// Shown when the installed executable cannot be moved aside. One or two
/// sentences, so the desktop UI can display it unchanged: it starts with
/// "Couldn't", stays under 240 characters, and avoids the phrases that UI
/// rewrites into a generic permission line ("access is denied", "os error").
pub const WINDOWS_UPDATE_REPLACE_DENIED: &str = "Couldn't replace Halterio's program file. \
Restart your PC (or end halterio.exe in Task Manager) and try again. If it still fails, \
rerun the installer for your user account, not under Program Files.";

/// Shown when the install directory refuses the staged copy.
pub const WINDOWS_UPDATE_NOT_WRITABLE: &str = "Couldn't write the update into Halterio's \
install folder. Run the installer again and install it for your user account, not under \
Program Files.";

/// Win32 `ERROR_ACCESS_DENIED`. `MoveFileExW(MOVEFILE_REPLACE_EXISTING)` returns
/// this when the destination is a running image.
const ERROR_ACCESS_DENIED: i32 = 5;
/// Win32 `ERROR_SHARING_VIOLATION`.
const ERROR_SHARING_VIOLATION: i32 = 32;

/// How many backup names to try: the canonical name, then `name-1` … `name-15`.
const BACKUP_SLOTS: u32 = 16;
/// Pauses between attempts. One more attempt runs after the last pause.
const RENAME_BACKOFF_MS: [u64; 3] = [25, 75, 200];

/// Filesystem operations the swap needs. Production uses [`StdFs`].
pub(crate) trait SwapFs {
    fn copy(&self, from: &Path, to: &Path) -> io::Result<u64>;
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;
    fn remove_file(&self, path: &Path) -> io::Result<()>;
    fn open(&self, path: &Path) -> io::Result<Box<dyn Read + '_>>;
    fn exists(&self, path: &Path) -> bool;
    fn list_prefix(&self, dir: &Path, prefix: &str) -> io::Result<Vec<PathBuf>>;
}

/// [`std::fs`] behind [`SwapFs`].
pub(crate) struct StdFs;

impl SwapFs for StdFs {
    fn copy(&self, from: &Path, to: &Path) -> io::Result<u64> {
        std::fs::copy(from, to)
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        std::fs::rename(from, to)
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        std::fs::remove_file(path)
    }

    fn open(&self, path: &Path) -> io::Result<Box<dyn Read + '_>> {
        Ok(Box::new(std::fs::File::open(path)?))
    }

    fn exists(&self, path: &Path) -> bool {
        path.exists()
    }

    fn list_prefix(&self, dir: &Path, prefix: &str) -> io::Result<Vec<PathBuf>> {
        let mut found = Vec::new();
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            if entry.file_name().to_string_lossy().starts_with(prefix) {
                found.push(entry.path());
            }
        }
        Ok(found)
    }
}

pub(crate) fn swap_into_place(
    fs: &impl SwapFs,
    staged: &Path,
    installed: &Path,
    backup_name: &str,
    incoming_name: &str,
    pause: &mut impl FnMut(Duration),
) -> anyhow::Result<()> {
    let directory = installed
        .parent()
        .context("installation has no parent directory")?;
    let incoming = directory.join(incoming_name);
    let expected = read_to_string(fs, &staged.with_file_name("sha256"))
        .context("reading the staged checksum")?;
    let expected = expected.trim().to_owned();

    // Copy and re-verify before touching the installation. A bad copy leaves
    // the launch path alone.
    if let Err(err) = fs.copy(staged, &incoming) {
        let _ = fs.remove_file(&incoming);
        return Err(copy_failed(err));
    }
    if let Err(err) = verify_copied(fs, &incoming, &expected) {
        let _ = fs.remove_file(&incoming);
        return Err(err).context("copying the staged update into the installation directory");
    }

    let backup = match move_installed_aside(fs, installed, directory, backup_name, pause) {
        Ok(path) => path,
        Err(err) => {
            let _ = fs.remove_file(&incoming);
            return Err(err);
        }
    };
    if let Err(err) = rename_with_retry(fs, &incoming, installed, pause) {
        // The installation must not be left missing.
        if let Err(restore) = rename_with_retry(fs, &backup, installed, pause) {
            return Err(restore).context("restoring the previous executable after a failed update");
        }
        let _ = fs.remove_file(&incoming);
        return Err(err).context("installing the updated executable");
    }
    Ok(())
}

/// Drop unlocked backups when `installed` is already in place.
///
/// When it is missing, the canonical backup is renamed back, as the previous
/// updater did. `apply` reaches this only while `installed` exists: it
/// canonicalizes that path first. A crash that removes `halterio.exe` leaves
/// nothing that can launch, so that machine needs the installer again.
pub(crate) fn recover_from_backup(
    fs: &impl SwapFs,
    installed: &Path,
    backup_name: &str,
) -> anyhow::Result<()> {
    let Some(directory) = installed.parent() else {
        return Ok(());
    };
    if fs.exists(installed) {
        let _ = remove_stale_backups(fs, directory, backup_name);
        return Ok(());
    }
    let primary = directory.join(backup_name);
    if !fs.exists(&primary) {
        return Ok(());
    }
    fs.rename(&primary, installed)
        .context("restoring the installation from its pre-update backup")?;
    Ok(())
}

/// Delete every unlocked `backup_name` and `backup_name-<n>` in `directory`.
/// A file that is still mapped (the engine's previous image) is left in place;
/// a later launch tries again. Returns the first removal error after attempting
/// every match.
pub(crate) fn remove_stale_backups(
    fs: &impl SwapFs,
    directory: &Path,
    backup_name: &str,
) -> io::Result<()> {
    let mut first_error = None;
    for path in list_backups(fs, directory, backup_name)? {
        if let Err(err) = fs.remove_file(&path)
            && err.kind() != io::ErrorKind::NotFound
            && first_error.is_none()
        {
            first_error = Some(err);
        }
    }
    match first_error {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

fn move_installed_aside(
    fs: &impl SwapFs,
    installed: &Path,
    directory: &Path,
    backup_name: &str,
    pause: &mut impl FnMut(Duration),
) -> anyhow::Result<PathBuf> {
    let mut blocked = None;
    for index in 0..BACKUP_SLOTS {
        let candidate = backup_path(directory, backup_name, index);
        if !clear_existing(fs, &candidate, &mut blocked) {
            continue;
        }
        match rename_with_retry(fs, installed, &candidate, pause) {
            Ok(()) => return Ok(candidate),
            Err(err) if is_blocked(&err) => {
                blocked = Some(err);
                // The destination appeared under us. Another name can still work.
                // A denial with no destination is the source file itself.
                if fs.exists(&candidate) {
                    continue;
                }
                break;
            }
            Err(err) => {
                return Err(err).context("moving the running executable aside for replacement");
            }
        }
    }
    if let Some(err) = &blocked {
        tracing::warn!(
            error = %err,
            "windows update could not move the installed executable aside"
        );
    } else {
        tracing::warn!("windows update found no free backup name");
    }
    Err(anyhow::Error::msg(WINDOWS_UPDATE_REPLACE_DENIED))
}

fn clear_existing(fs: &impl SwapFs, path: &Path, blocked: &mut Option<io::Error>) -> bool {
    if !fs.exists(path) {
        return true;
    }
    match fs.remove_file(path) {
        Ok(()) => !fs.exists(path),
        Err(err) if err.kind() == io::ErrorKind::NotFound => !fs.exists(path),
        Err(err) => {
            if fs.exists(path) {
                *blocked = Some(err);
                false
            } else {
                true
            }
        }
    }
}

fn rename_with_retry(
    fs: &impl SwapFs,
    from: &Path,
    to: &Path,
    pause: &mut impl FnMut(Duration),
) -> io::Result<()> {
    let mut delays = RENAME_BACKOFF_MS.into_iter();
    loop {
        match fs.rename(from, to) {
            Ok(()) => return Ok(()),
            Err(err) if is_blocked(&err) => {
                let Some(delay_ms) = delays.next() else {
                    return Err(err);
                };
                pause(Duration::from_millis(delay_ms));
            }
            Err(err) => return Err(err),
        }
    }
}

fn copy_failed(err: io::Error) -> anyhow::Error {
    if is_blocked(&err) {
        tracing::warn!(error = %err, "windows update could not copy into the install folder");
        anyhow::Error::msg(WINDOWS_UPDATE_NOT_WRITABLE)
    } else {
        io_anyhow(
            err,
            "copying the staged update into the installation directory",
        )
    }
}

fn io_anyhow(err: io::Error, context: &'static str) -> anyhow::Error {
    Err::<(), io::Error>(err).context(context).unwrap_err()
}

fn is_blocked(err: &io::Error) -> bool {
    matches!(
        err.raw_os_error(),
        Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION)
    ) || err.kind() == io::ErrorKind::PermissionDenied
}

fn verify_copied(fs: &impl SwapFs, path: &Path, expected: &str) -> anyhow::Result<()> {
    let digest = sha256_hex(fs, path)?;
    ensure!(
        digest.eq_ignore_ascii_case(expected.trim()),
        "staged update checksum mismatch"
    );
    Ok(())
}

fn sha256_hex(fs: &impl SwapFs, path: &Path) -> io::Result<String> {
    let mut reader = fs.open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 65536];
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn read_to_string(fs: &impl SwapFs, path: &Path) -> io::Result<String> {
    let mut reader = fs.open(path)?;
    let mut text = String::new();
    reader.read_to_string(&mut text)?;
    Ok(text)
}

fn backup_path(directory: &Path, backup_name: &str, index: u32) -> PathBuf {
    if index == 0 {
        directory.join(backup_name)
    } else {
        directory.join(format!("{backup_name}-{index}"))
    }
}

fn backup_index(name: &str, backup_name: &str) -> Option<u32> {
    if name == backup_name {
        return Some(0);
    }
    let rest = name.strip_prefix(backup_name)?.strip_prefix('-')?;
    if rest.is_empty() || rest.starts_with('0') || !rest.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    rest.parse()
        .ok()
        .filter(|index| (1..BACKUP_SLOTS).contains(index))
}

fn list_backups(fs: &impl SwapFs, directory: &Path, backup_name: &str) -> io::Result<Vec<PathBuf>> {
    let entries = match fs.list_prefix(directory, backup_name) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    Ok(entries
        .into_iter()
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| backup_index(name, backup_name).is_some())
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use super::*;

    const BACKUP: &str = "halterio.exe.old";
    const INCOMING: &str = ".halterio-update-incoming.exe";
    /// One try, then one try after each pause in [`RENAME_BACKOFF_MS`].
    const RENAME_ATTEMPTS: usize = RENAME_BACKOFF_MS.len() + 1;

    struct MemFs {
        files: Mutex<BTreeMap<PathBuf, Vec<u8>>>,
        /// `remove_file` fails with os error 5 and the bytes stay.
        undeletable: Mutex<BTreeSet<PathBuf>>,
        /// `rename` whose source is here fails with os error 32.
        immovable: Mutex<BTreeSet<PathBuf>>,
        /// `rename` whose destination is here fails with os error 5.
        no_replace: Mutex<BTreeSet<PathBuf>>,
        /// First N rename calls fail with os error 5.
        rename_denials: AtomicUsize,
        /// `copy` fails with os error 5.
        deny_copy: AtomicBool,
        renames: Mutex<Vec<(PathBuf, PathBuf)>>,
    }

    impl MemFs {
        fn new() -> Self {
            Self {
                files: Mutex::new(BTreeMap::new()),
                undeletable: Mutex::new(BTreeSet::new()),
                immovable: Mutex::new(BTreeSet::new()),
                no_replace: Mutex::new(BTreeSet::new()),
                rename_denials: AtomicUsize::new(0),
                deny_copy: AtomicBool::new(false),
                renames: Mutex::new(Vec::new()),
            }
        }

        fn bytes(&self, path: &Path) -> Option<Vec<u8>> {
            self.files.lock().expect("mem fs").get(path).cloned()
        }

        fn write(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
            self.files
                .lock()
                .expect("mem fs")
                .insert(path.to_path_buf(), bytes.to_vec());
            Ok(())
        }
    }

    impl SwapFs for MemFs {
        fn copy(&self, from: &Path, to: &Path) -> io::Result<u64> {
            if self.deny_copy.load(Ordering::Relaxed) {
                return Err(io::Error::from_raw_os_error(ERROR_ACCESS_DENIED));
            }
            let mut files = self.files.lock().expect("mem fs");
            let bytes = files
                .get(from)
                .cloned()
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "missing source"))?;
            let len = bytes.len() as u64;
            files.insert(to.to_path_buf(), bytes);
            Ok(len)
        }

        fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
            self.renames
                .lock()
                .expect("mem fs")
                .push((from.to_path_buf(), to.to_path_buf()));
            if self.rename_denials.load(Ordering::Relaxed) > 0 {
                self.rename_denials.fetch_sub(1, Ordering::Relaxed);
                return Err(io::Error::from_raw_os_error(ERROR_ACCESS_DENIED));
            }
            if self.immovable.lock().expect("mem fs").contains(from) {
                return Err(io::Error::from_raw_os_error(ERROR_SHARING_VIOLATION));
            }
            if self.no_replace.lock().expect("mem fs").contains(to) {
                return Err(io::Error::from_raw_os_error(ERROR_ACCESS_DENIED));
            }
            let mut files = self.files.lock().expect("mem fs");
            let bytes = files
                .remove(from)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "missing source"))?;
            files.insert(to.to_path_buf(), bytes);
            Ok(())
        }

        fn remove_file(&self, path: &Path) -> io::Result<()> {
            if self.undeletable.lock().expect("mem fs").contains(path) {
                return Err(io::Error::from_raw_os_error(ERROR_ACCESS_DENIED));
            }
            match self.files.lock().expect("mem fs").remove(path) {
                Some(_) => Ok(()),
                None => Err(io::Error::new(io::ErrorKind::NotFound, "missing")),
            }
        }

        fn open(&self, path: &Path) -> io::Result<Box<dyn Read + '_>> {
            let bytes = self
                .bytes(path)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "missing"))?;
            Ok(Box::new(std::io::Cursor::new(bytes)))
        }

        fn exists(&self, path: &Path) -> bool {
            self.files.lock().expect("mem fs").contains_key(path)
        }

        fn list_prefix(&self, dir: &Path, prefix: &str) -> io::Result<Vec<PathBuf>> {
            let files = self.files.lock().expect("mem fs");
            Ok(files
                .keys()
                .filter(|path| {
                    path.parent() == Some(dir)
                        && path
                            .file_name()
                            .and_then(|name| name.to_str())
                            .is_some_and(|name| name.starts_with(prefix))
                })
                .cloned()
                .collect())
        }
    }

    fn staged_layout(current: &[u8], update: &[u8]) -> (MemFs, PathBuf, PathBuf) {
        let fs = MemFs::new();
        let installed = PathBuf::from("install").join("halterio.exe");
        let staged = PathBuf::from("stage").join("halterio.exe");
        fs.write(&installed, current).unwrap();
        fs.write(&staged, update).unwrap();
        fs.write(
            &staged.with_file_name("sha256"),
            format!("{:x}", Sha256::digest(update)).as_bytes(),
        )
        .unwrap();
        (fs, staged, installed)
    }

    fn swap(
        fs: &MemFs,
        staged: &Path,
        installed: &Path,
        pause: &mut impl FnMut(Duration),
    ) -> anyhow::Result<()> {
        swap_into_place(fs, staged, installed, BACKUP, INCOMING, pause)
    }

    #[test]
    fn refusal_messages_fit_the_desktop_error_filter() {
        for message in [WINDOWS_UPDATE_REPLACE_DENIED, WINDOWS_UPDATE_NOT_WRITABLE] {
            assert!(message.starts_with("Couldn't"), "{message}");
            assert!(
                message.chars().count() <= 240,
                "{} chars",
                message.chars().count()
            );
            assert!(!message.contains('\n'));
            let lower = message.to_ascii_lowercase();
            for mark in [
                "os error",
                "access is denied",
                "permission denied",
                "error:",
                "::",
            ] {
                assert!(!lower.contains(mark), "{mark} in {message}");
            }
            assert!(message.contains("installer"), "{message}");
            assert!(message.contains("user account"), "{message}");
        }
    }

    /// A previous update left `halterio.exe.old` mapped (the engine still runs
    /// from it). Replacing that name fails with access denied; the swap must
    /// install anyway and leave the locked bytes untouched.
    #[test]
    fn locked_backup_is_left_in_place_and_the_swap_uses_another_name() {
        let (fs, staged, installed) = staged_layout(b"current image", b"new image");
        let backup = PathBuf::from("install").join(BACKUP);
        fs.write(&backup, b"locked previous").unwrap();
        fs.undeletable
            .lock()
            .expect("mem fs")
            .insert(backup.clone());
        fs.no_replace.lock().expect("mem fs").insert(backup.clone());

        swap(&fs, &staged, &installed, &mut |_| {}).expect("swap should succeed");

        assert_eq!(fs.bytes(&installed).unwrap(), b"new image");
        assert_eq!(fs.bytes(&backup).unwrap(), b"locked previous");
        let moved = PathBuf::from("install").join(format!("{BACKUP}-1"));
        assert_eq!(fs.bytes(&moved).unwrap(), b"current image");
        let renames = fs.renames.lock().expect("mem fs").clone();
        assert!(
            !renames.iter().any(|(_, to)| to == &backup),
            "renamed onto the locked backup: {renames:?}"
        );
        assert!(!fs.exists(&PathBuf::from("install").join(INCOMING)));

        // Launch cleanup drops the image we just moved aside and keeps the one
        // a process still has mapped.
        let error = remove_stale_backups(&fs, Path::new("install"), BACKUP).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(ERROR_ACCESS_DENIED));
        assert_eq!(fs.bytes(&backup).unwrap(), b"locked previous");
        assert!(fs.bytes(&moved).is_none());
    }

    #[test]
    fn permission_denied_rename_explains_what_to_do_and_keeps_the_installation() {
        let (fs, staged, installed) = staged_layout(b"current image", b"new image");
        fs.rename_denials
            .store(RENAME_ATTEMPTS + 2, Ordering::Relaxed);
        let mut pauses = 0usize;

        let error = swap(&fs, &staged, &installed, &mut |_| pauses += 1).unwrap_err();

        assert_eq!(error.to_string(), WINDOWS_UPDATE_REPLACE_DENIED);
        assert!(!error.to_string().contains("os error"));
        assert_eq!(fs.bytes(&installed).unwrap(), b"current image");
        assert!(!fs.exists(&PathBuf::from("install").join(INCOMING)));
        assert!(!fs.exists(&PathBuf::from("install").join(BACKUP)));
        assert_eq!(pauses, RENAME_ATTEMPTS - 1);
    }

    /// Every `halterio.exe.old` and `halterio.exe.old-<n>` slot is still mapped.
    /// The swap stops with the actionable error and does not touch the install.
    #[test]
    fn every_backup_slot_locked_keeps_the_installation() {
        let (fs, staged, installed) = staged_layout(b"current image", b"new image");
        for index in 0..BACKUP_SLOTS {
            let path = backup_path(Path::new("install"), BACKUP, index);
            fs.write(&path, format!("locked {index}").as_bytes())
                .unwrap();
            fs.undeletable.lock().expect("mem fs").insert(path.clone());
            fs.no_replace.lock().expect("mem fs").insert(path);
        }

        let error = swap(&fs, &staged, &installed, &mut |_| {}).unwrap_err();

        assert_eq!(error.to_string(), WINDOWS_UPDATE_REPLACE_DENIED);
        assert_eq!(fs.bytes(&installed).unwrap(), b"current image");
        assert!(!fs.exists(&PathBuf::from("install").join(INCOMING)));
        let renames = fs.renames.lock().expect("mem fs").clone();
        assert!(
            !renames.iter().any(|(from, _)| from == &installed),
            "moved the installed executable: {renames:?}"
        );
        for index in 0..BACKUP_SLOTS {
            let path = backup_path(Path::new("install"), BACKUP, index);
            assert_eq!(
                fs.bytes(&path).unwrap(),
                format!("locked {index}").as_bytes()
            );
        }
    }

    #[test]
    fn a_denied_rename_that_clears_is_retried_and_then_installs() {
        let (fs, staged, installed) = staged_layout(b"current image", b"new image");
        fs.rename_denials.store(2, Ordering::Relaxed);
        let mut pauses = 0usize;

        swap(&fs, &staged, &installed, &mut |delay| {
            assert!(!delay.is_zero());
            pauses += 1;
        })
        .unwrap();

        assert_eq!(pauses, 2);
        assert_eq!(fs.bytes(&installed).unwrap(), b"new image");
        assert_eq!(
            fs.bytes(&PathBuf::from("install").join(BACKUP)).unwrap(),
            b"current image"
        );
    }

    #[test]
    fn a_failed_install_rename_restores_the_previous_executable() {
        let (fs, staged, installed) = staged_layout(b"current image", b"new image");
        let incoming = PathBuf::from("install").join(INCOMING);
        fs.immovable.lock().expect("mem fs").insert(incoming);

        let error = swap(&fs, &staged, &installed, &mut |_| {}).unwrap_err();

        assert!(
            error
                .to_string()
                .contains("installing the updated executable"),
            "unexpected error: {error:#}"
        );
        assert_eq!(fs.bytes(&installed).unwrap(), b"current image");
        assert!(fs.bytes(&PathBuf::from("install").join(BACKUP)).is_none());
    }

    #[test]
    fn a_corrupt_copy_is_rejected_before_the_installation_moves() {
        let (fs, staged, installed) = staged_layout(b"current image", b"new image");
        fs.write(&staged, b"tampered").unwrap();

        let error = swap(&fs, &staged, &installed, &mut |_| {}).unwrap_err();

        assert!(
            error.to_string().contains("copying the staged update"),
            "unexpected error: {error:#}"
        );
        assert_eq!(fs.bytes(&installed).unwrap(), b"current image");
        assert!(fs.bytes(&PathBuf::from("install").join(BACKUP)).is_none());
    }

    #[test]
    fn a_directory_that_refuses_the_copy_names_the_per_user_installer() {
        let (fs, staged, installed) = staged_layout(b"current image", b"new image");
        fs.deny_copy.store(true, Ordering::Relaxed);

        let error = swap(&fs, &staged, &installed, &mut |_| {}).unwrap_err();

        assert_eq!(error.to_string(), WINDOWS_UPDATE_NOT_WRITABLE);
        assert!(!error.to_string().contains("os error"));
        assert_eq!(fs.bytes(&installed).unwrap(), b"current image");
        assert!(!fs.exists(&PathBuf::from("install").join(INCOMING)));
        assert!(fs.bytes(&PathBuf::from("install").join(BACKUP)).is_none());
    }

    #[test]
    fn std_fs_swap_replaces_the_executable_and_recovery_clears_the_backup() {
        let install = tempfile::tempdir().unwrap();
        let stage = tempfile::tempdir().unwrap();
        let installed = install.path().join("halterio.exe");
        std::fs::write(&installed, b"old").unwrap();
        let staged = stage.path().join("halterio.exe");
        std::fs::write(&staged, b"new").unwrap();
        std::fs::write(
            staged.with_file_name("sha256"),
            format!("{:x}", Sha256::digest(b"new")),
        )
        .unwrap();

        swap_into_place(&StdFs, &staged, &installed, BACKUP, INCOMING, &mut |_| {}).unwrap();
        assert_eq!(std::fs::read(&installed).unwrap(), b"new");
        assert_eq!(std::fs::read(install.path().join(BACKUP)).unwrap(), b"old");

        recover_from_backup(&StdFs, &installed, BACKUP).unwrap();
        assert_eq!(std::fs::read(&installed).unwrap(), b"new");
        assert!(!install.path().join(BACKUP).exists());
    }
}
