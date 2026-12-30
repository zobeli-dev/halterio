//! Which folder this data directory is: `{data_dir}/installation.json`.
//!
//! A data directory remembers work a restart picks back up: turns the engine
//! cut off, waits for a usage limit, schedules, goals. Copy the folder and
//! open the copy, and all of it would start a second time, in the original's
//! checkouts. So the engine writes down where the folder is, and a folder
//! that isn't where its record says is a copy, or was moved: that boot starts
//! nothing by itself ([`crate::boot_hold`]) until the person says it is
//! theirs ([`adopt`]).
//!
//! The record is the folder's canonical path plus the file system's own ids
//! for the folder and for `engine.lock`, which is opened and never replaced.
//! The path must agree (letter case aside, for a volume that ignores it), and
//! one id must: a copy put where the original was has neither. A copy never
//! keeps an id, and app and OS updates, reboots and a path through a symlink
//! change none of them. Ids count only on file systems that keep them; on the
//! others the path decides alone.
//!
//! What this can't see: a folder copied before the record existed (it has
//! none, and the first boot adopts it), and a clone of the whole disk or
//! virtual machine, which is the same folder with the same ids. For both,
//! open the copy with `--no-resume`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const FILE: &str = "installation.json";
const LOCK_FILE: &str = "engine.lock";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    path: String,
    /// The folder's id; absent where the file system keeps none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    folder: Option<String>,
    /// `engine.lock`'s id: a second witness, should the folder be replaced
    /// around the files (a restore in place).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lock: Option<String>,
}

impl Record {
    fn of(data_dir: &Path) -> std::io::Result<Self> {
        let path = std::fs::canonicalize(data_dir)?;
        let keeps = ids::kept(&path);
        let id = |path: &Path| keeps.then(|| ids::of(path)).flatten();
        Ok(Self {
            folder: id(&path),
            lock: id(&path.join(LOCK_FILE)),
            path: path.to_string_lossy().into_owned(),
        })
    }

    /// Whether `now` is the folder this record was made in.
    fn is(&self, now: &Self) -> bool {
        if self.path.to_lowercase() != now.path.to_lowercase() {
            return false;
        }
        let pairs = [(&self.folder, &now.folder), (&self.lock, &now.lock)];
        let mut both = pairs
            .iter()
            .filter_map(|(was, is)| was.as_ref().zip(is.as_ref()))
            .peekable();
        both.peek().is_none() || both.any(|(was, is)| was == is)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// The folder is where its record says, or had none and was adopted.
    Ours,
    /// A copy, or moved.
    Elsewhere,
}

fn path(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE)
}

/// Compare the folder with its record, for a boot that holds the instance
/// lock. A folder without one is adopted silently: the first boot after the
/// update, or a new installation. A record that can't be read or written
/// never stands in a boot's way.
pub fn check(data_dir: &Path) -> Standing {
    let now = match Record::of(data_dir) {
        Ok(now) => now,
        Err(error) => {
            tracing::warn!(%error, "couldn't tell which folder the data directory is");
            return Standing::Ours;
        }
    };
    let was = match std::fs::read(path(data_dir)) {
        Ok(bytes) => serde_json::from_slice::<Record>(&bytes)
            .inspect_err(|error| tracing::warn!(%error, "installation record unreadable"))
            .ok(),
        Err(_) => None,
    };
    if let Some(was) = &was
        && !was.is(&now)
    {
        tracing::warn!(was = %was.path, now = %now.path,
            "this data directory is a copy, or was moved");
        return Standing::Elsewhere;
    }
    if was.as_ref() != Some(&now)
        && let Err(error) = write(data_dir, &now)
    {
        tracing::warn!(%error, "couldn't record which folder the data directory is");
    }
    Standing::Ours
}

/// “This is my Halterio now”: the folder is ours from here on.
pub fn adopt(data_dir: &Path) -> std::io::Result<()> {
    write(data_dir, &Record::of(data_dir)?)
}

fn write(data_dir: &Path, record: &Record) -> std::io::Result<()> {
    let bytes = serde_json::to_vec_pretty(record)?;
    halterio_rpc::private_fs::write_private_atomic(&path(data_dir), &bytes)
}

/// macOS: APFS and HFS+ keep a file's id for its life; a mounted share or a
/// FAT disk may number files anew on each mount.
#[cfg(target_os = "macos")]
mod ids {
    use std::path::Path;

    pub fn kept(path: &Path) -> bool {
        use std::os::unix::ffi::OsStrExt;
        let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
            return false;
        };
        let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statfs(path.as_ptr(), &mut stat) } != 0 {
            return false;
        }
        let name = unsafe { std::ffi::CStr::from_ptr(stat.f_fstypename.as_ptr()) };
        matches!(name.to_bytes(), b"apfs" | b"hfs")
    }

    pub fn of(path: &Path) -> Option<String> {
        super::inode(path)
    }
}

/// Linux: the disk file systems that keep inode numbers. Not the volume's
/// device number, which can change with every boot.
#[cfg(target_os = "linux")]
mod ids {
    use std::path::Path;

    const EXT: i64 = 0xEF53;
    const XFS: i64 = 0x5846_5342;
    const BTRFS: i64 = 0x9123_683E;
    const F2FS: i64 = 0xF2F5_2010;
    const ZFS: i64 = 0x2FC1_2FC1;

    pub fn kept(path: &Path) -> bool {
        use std::os::unix::ffi::OsStrExt;
        let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
            return false;
        };
        let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statfs(path.as_ptr(), &mut stat) } != 0 {
            return false;
        }
        #[allow(clippy::unnecessary_cast)] // the type differs by target
        let kind = stat.f_type as i64 & 0xFFFF_FFFF;
        [EXT, XFS, BTRFS, F2FS, ZFS].contains(&kind)
    }

    pub fn of(path: &Path) -> Option<String> {
        super::inode(path)
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn inode(path: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path)
        .ok()
        .map(|meta| meta.ino().to_string())
}

/// Windows: NTFS and ReFS keep a file's id for its life. The volume's serial
/// number goes with it: the same id on another disk is another file.
#[cfg(windows)]
mod ids {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;

    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, GetFileInformationByHandle, GetVolumeInformationW, GetVolumePathNameW,
    };

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain([0]).collect()
    }

    pub fn kept(path: &Path) -> bool {
        let mut root = [0u16; 512];
        let mut name = [0u16; 64];
        let ok = unsafe {
            GetVolumePathNameW(wide(path).as_ptr(), root.as_mut_ptr(), root.len() as u32) != 0
                && GetVolumeInformationW(
                    root.as_ptr(),
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    name.as_mut_ptr(),
                    name.len() as u32,
                ) != 0
        };
        let len = name.iter().position(|unit| *unit == 0).unwrap_or(0);
        ok && matches!(
            String::from_utf16_lossy(&name[..len]).as_str(),
            "NTFS" | "ReFS"
        )
    }

    pub fn of(path: &Path) -> Option<String> {
        // Asks for no access, so a locked `engine.lock` opens too; the flag
        // is what lets a folder be opened.
        let file = std::fs::OpenOptions::new()
            .access_mode(0)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
            .ok()?;
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        (unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } != 0).then(|| {
            let id = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
            format!("{:08x}-{id:016x}", info.dwVolumeSerialNumber)
        })
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod ids {
    use std::path::Path;

    pub fn kept(_: &Path) -> bool {
        false
    }

    pub fn of(_: &Path) -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data_dir(parent: &Path, name: &str) -> PathBuf {
        let dir = parent.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(LOCK_FILE), b"").unwrap();
        dir
    }

    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap().flatten() {
            std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
        }
    }

    #[test]
    fn the_first_boot_adopts_and_later_ones_agree() {
        let dir = tempfile::tempdir().unwrap();
        let home = data_dir(dir.path(), "halterio");
        assert_eq!(check(&home), Standing::Ours);
        assert!(path(&home).is_file());
        assert_eq!(check(&home), Standing::Ours);
    }

    #[test]
    fn a_copy_and_a_moved_folder_are_elsewhere_until_adopted() {
        let dir = tempfile::tempdir().unwrap();
        let home = data_dir(dir.path(), "halterio");
        check(&home);
        let copied = dir.path().join("backup");
        copy(&home, &copied);
        assert_eq!(check(&copied), Standing::Elsewhere);
        assert_eq!(
            check(&copied),
            Standing::Elsewhere,
            "asking changes nothing"
        );
        assert_eq!(check(&home), Standing::Ours, "the original is untouched");
        adopt(&copied).unwrap();
        assert_eq!(check(&copied), Standing::Ours);

        let moved = dir.path().join("moved");
        std::fs::rename(&home, &moved).unwrap();
        assert_eq!(check(&moved), Standing::Elsewhere);
    }

    /// The original renamed away and a copy put in its place: same path.
    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    fn a_copy_where_the_original_was_is_elsewhere() {
        let dir = tempfile::tempdir().unwrap();
        let home = data_dir(dir.path(), "halterio");
        if !ids::kept(&home) {
            return; // a file system without ids: the path decides alone
        }
        check(&home);
        let aside = dir.path().join("aside");
        std::fs::rename(&home, &aside).unwrap();
        copy(&aside, &home);
        assert_eq!(check(&home), Standing::Elsewhere);
    }

    #[test]
    fn one_id_is_enough_and_no_ids_leave_it_to_the_path() {
        let record = |path: &str, folder: Option<&str>, lock: Option<&str>| Record {
            path: path.into(),
            folder: folder.map(Into::into),
            lock: lock.map(Into::into),
        };
        let was = record("/Users/me/.halterio", Some("1"), Some("2"));
        assert!(was.is(&record("/Users/me/.Halterio", Some("1"), Some("2"))));
        assert!(was.is(&record("/Users/me/.halterio", Some("9"), Some("2"))));
        assert!(was.is(&record("/Users/me/.halterio", Some("1"), Some("9"))));
        assert!(!was.is(&record("/Users/me/.halterio", Some("8"), Some("9"))));
        assert!(was.is(&record("/Users/me/.halterio", None, None)));
        assert!(!was.is(&record("/Volumes/x/.halterio", Some("1"), Some("2"))));
    }

    #[test]
    #[cfg(unix)]
    fn a_symlink_to_the_folder_is_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let home = data_dir(dir.path(), "halterio");
        check(&home);
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&home, &link).unwrap();
        assert_eq!(check(&link), Standing::Ours);
    }

    #[test]
    fn an_unreadable_record_is_written_again() {
        let dir = tempfile::tempdir().unwrap();
        let home = data_dir(dir.path(), "halterio");
        std::fs::write(path(&home), b"{ not json").unwrap();
        assert_eq!(check(&home), Standing::Ours);
        assert!(serde_json::from_slice::<Record>(&std::fs::read(path(&home)).unwrap()).is_ok());
    }
}
