//! Links that open a folder as a project: `halterio://open/folder?path=<folder>`
//! (scripts, benchmarks, other apps) and `file://` folder URLs (Finder's Open
//! With, `open -a Halterio <folder>`). The shell makes the folder a project on
//! this device — the one already there when it exists — and lands on its
//! new-session canvas (`shell/open_folder.rs`).

use std::path::PathBuf;

/// The link's scheme, host and path, before `?path=`.
pub const OPEN_FOLDER_LINK: &str = "halterio://open/folder";

/// `halterio://open/folder?path=/Users/me/project`, with the path encoded.
pub fn open_folder_link(path: &str) -> String {
    let mut url = url::Url::parse(OPEN_FOLDER_LINK).expect("a valid base link");
    url.query_pairs_mut().append_pair("path", path);
    url.into()
}

/// Whether `link` asks to open a folder at all, so a link that names no
/// usable folder gets a folder error, not "isn't a session link".
pub fn is_open_folder_link(link: &str) -> bool {
    let lower = link.to_ascii_lowercase();
    lower.starts_with("file://")
        || lower == OPEN_FOLDER_LINK
        || lower.starts_with(&format!("{OPEN_FOLDER_LINK}?"))
        || lower.starts_with(&format!("{OPEN_FOLDER_LINK}/"))
}

/// The absolute folder path `link` names, or why it names none. Whether the
/// folder exists is the caller's check: it runs where the folder would be.
pub fn folder_from_link(link: &str) -> Result<PathBuf, &'static str> {
    let url = url::Url::parse(link).map_err(|_| "the link isn’t a valid URL")?;
    let path = match url.scheme() {
        "file" => url
            .to_file_path()
            .map_err(|_| "the link doesn’t name a folder on this computer")?,
        "halterio" => {
            if url.host_str() != Some("open") || url.path().trim_end_matches('/') != "/folder" {
                return Err("the link isn’t a folder link");
            }
            let value = url
                .query_pairs()
                .find_map(|(key, value)| (key == "path").then(|| value.into_owned()))
                .ok_or("the link has no folder path")?;
            PathBuf::from(value)
        }
        _ => return Err("the link isn’t a folder link"),
    };
    // Before anything touches the path: on Windows even checking that a
    // `\\server\share` folder exists sends the person's NTLM hash (LO-8).
    if is_network_path_text(&path.to_string_lossy()) {
        return Err("folders on another computer can’t be opened from a link");
    }
    if !path.is_absolute() {
        return Err("the folder path isn’t absolute");
    }
    Ok(trim_trailing_separators(path))
}

/// What the confirmation before adding a linked folder says (LO-8).
pub fn confirm_body(path: &std::path::Path) -> String {
    format!(
        "A link asked Halterio to add {} as a project on this computer. Add it only if you opened this link yourself and trust the folder.",
        path.display()
    )
}

/// Whether `text` names a folder on another computer by its spelling alone:
/// a UNC path (`\\server\share`, `//server/share`, `\\?\UNC\…`, device
/// paths `\\.\…`), an `smb:`/`afp:`/`nfs:` address, or an automounted
/// network folder (`/net/…`, `/Network/…`), which even a `stat` would mount.
/// A verbatim local path (`\\?\C:\…`) is fine.
pub fn is_network_path_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase().replace('\\', "/");
    if let Some(rest) = lower.strip_prefix("//?/") {
        return !(rest.len() >= 2 && rest.as_bytes()[1] == b':');
    }
    if lower.starts_with("//") {
        return true;
    }
    if ["smb:", "afp:", "nfs:", "cifs:", "webdav:", "ftp:"]
        .iter()
        .any(|scheme| lower.starts_with(scheme))
    {
        return true;
    }
    // macOS volumes are usually case-insensitive: `/network` is `/Network`.
    // `.` and `..` are resolved first, and the Data volume's own spelling
    // of the same folders counts too (review F2-18).
    let lower = normalize_absolute(&lower);
    let lower = lower
        .strip_prefix("/system/volumes/data")
        .filter(|rest| rest.is_empty() || rest.starts_with('/'))
        .map_or(lower.clone(), |rest| if rest.is_empty() { "/".into() } else { rest.to_string() });
    let is_under = |root: &str| lower == root || lower.starts_with(&format!("{root}/"));
    is_under("/net") || is_under("/network")
}

/// `/a/./b/../c` → `/a/c`, lexically (nothing on disk is touched). A path
/// that isn't absolute is returned as it is.
fn normalize_absolute(path: &str) -> String {
    if !path.starts_with('/') {
        return path.to_string();
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    format!("/{}", parts.join("/"))
}

/// Why `path` can't be opened from a link because it is on another
/// computer, or `None`. The spelling first ([`is_network_path_text`]), then
/// the mounted volume it is on: SMB, AFP, NFS or WebDAV on macOS and Linux,
/// a mapped network drive on Windows. Called before anything else touches
/// the folder.
pub fn network_folder(path: &std::path::Path) -> Option<&'static str> {
    const REASON: &str = "Folders on another computer can’t be opened from a link. Add it with New project instead.";
    if is_network_path_text(&path.to_string_lossy()) || on_network_volume(path) {
        return Some(REASON);
    }
    None
}

#[cfg(target_os = "macos")]
fn on_network_volume(path: &std::path::Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c_path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return true;
    };
    // SAFETY: statfs writes into a zeroed struct we own; the path is a valid
    // NUL-terminated C string.
    let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(c_path.as_ptr(), &mut stat) } != 0 {
        return false;
    }
    let name: Vec<u8> = stat
        .f_fstypename
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    matches!(
        name.as_slice(),
        b"smbfs" | b"afpfs" | b"nfs" | b"webdav" | b"cifs" | b"ftp"
    )
}

#[cfg(all(unix, not(target_os = "macos")))]
fn on_network_volume(path: &std::path::Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c_path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return true;
    };
    // SAFETY: as above.
    let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(c_path.as_ptr(), &mut stat) } != 0 {
        return false;
    }
    // NFS, SMB, CIFS, SMB2, AFS, Coda.
    const NETWORK: [i64; 6] = [0x6969, 0x517B, 0xFF53_4D42, 0xFE53_4D42, 0x5346_414F, 0x7375_7245];
    #[allow(clippy::unnecessary_cast)]
    let kind = stat.f_type as i64 & 0xFFFF_FFFF;
    NETWORK.contains(&kind)
}

#[cfg(windows)]
fn on_network_volume(path: &std::path::Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Component, Prefix};
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    let letter = match prefix.kind() {
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => letter,
        _ => return true,
    };
    let root: Vec<u16> = std::ffi::OsStr::new(&format!("{}:\\", letter as char))
        .encode_wide()
        .chain(Some(0))
        .collect();
    // SAFETY: a NUL-terminated wide string we own.
    let kind = unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(root.as_ptr()) };
    kind == 4 // DRIVE_REMOTE
}

#[cfg(not(any(unix, windows)))]
fn on_network_volume(_path: &std::path::Path) -> bool {
    false
}

/// `/a/b/` and `/a/b` are one folder; the project keeps the shorter form,
/// as the folder picker does. The root stays `/`.
fn trim_trailing_separators(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    let trimmed = text.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() || trimmed.ends_with(':') {
        return path;
    }
    PathBuf::from(trimmed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn reads_the_folder_of_a_halterio_link() {
        assert_eq!(
            folder_from_link("halterio://open/folder?path=%2FUsers%2Fme%2Fmy%20project"),
            Ok(PathBuf::from("/Users/me/my project"))
        );
        assert_eq!(
            folder_from_link("halterio://open/folder?path=/Users/me/arena/halterio/"),
            Ok(PathBuf::from("/Users/me/arena/halterio"))
        );
        assert_eq!(
            folder_from_link("halterio://open/folder/?other=1&path=/tmp"),
            Ok(PathBuf::from("/tmp"))
        );
        assert_eq!(
            folder_from_link("halterio://open/folder?path=/"),
            Ok(PathBuf::from("/"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn reads_a_file_url() {
        assert_eq!(
            folder_from_link("file:///Users/me/my%20project/"),
            Ok(PathBuf::from("/Users/me/my project"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_link_round_trips_a_path() {
        let path = "/Users/me/a b/c&d?e#f%g";
        let link = open_folder_link(path);
        assert!(link.starts_with("halterio://open/folder?path="));
        assert!(is_open_folder_link(&link));
        assert_eq!(folder_from_link(&link), Ok(PathBuf::from(path)));
    }

    #[test]
    fn refuses_folders_on_another_computer_by_their_spelling() {
        for text in [
            r"\\evil\share",
            "//evil/share",
            r"\\?\UNC\evil\share",
            r"\\.\pipe\x",
            "smb://evil/share",
            "afp://evil/share",
            "/net/evil/share",
            "/Network/Servers/evil",
            "/NET/evil",
            // F2-18: spelled around the check.
            "/../net/evil/x",
            "/./Network/x",
            "/tmp/../net/evil",
            "/System/Volumes/Data/net/evil/x",
            "/System/Volumes/Data/Network/x",
        ] {
            assert!(is_network_path_text(text), "{text}");
        }
        for text in [r"C:\Users\me\repo", r"\\?\C:\repo", "/Users/me/net", "/netbox", "/networks/x", "/System/Volumes/Data/Users/me/repo", "/net/../Users/me"] {
            assert!(!is_network_path_text(text), "{text}");
        }
        assert!(folder_from_link("halterio://open/folder?path=%5C%5Cevil%5Cshare").is_err());
        assert!(folder_from_link("halterio://open/folder?path=//evil/share").is_err());
        assert!(folder_from_link("halterio://open/folder?path=/net/evil/repo").is_err());
        assert!(network_folder(std::path::Path::new("/net/evil/repo")).is_some());
    }

    #[test]
    fn the_confirmation_names_the_folder() {
        let body = confirm_body(std::path::Path::new("/Users/me/repo"));
        assert!(body.contains("/Users/me/repo"), "{body}");
    }

    #[cfg(unix)]
    #[test]
    fn a_local_folder_is_not_a_network_folder() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(network_folder(dir.path()), None);
    }

    #[test]
    fn refuses_links_that_name_no_usable_folder() {
        assert!(folder_from_link("halterio://open/folder").is_err());
        assert!(folder_from_link("halterio://open/folder?path=relative/dir").is_err());
        assert!(folder_from_link("halterio://open/chat/x?workspace=y").is_err());
        assert!(folder_from_link("https://example.com/?path=/tmp").is_err());
        assert!(folder_from_link("not a url").is_err());
    }

    #[test]
    fn only_folder_links_are_folder_links() {
        assert!(is_open_folder_link("halterio://open/folder?path=/tmp"));
        assert!(is_open_folder_link("halterio://open/folder"));
        assert!(is_open_folder_link("file:///tmp/"));
        assert!(!is_open_folder_link("halterio://open/folders"));
        assert!(!is_open_folder_link("halterio://open/chat/x?workspace=y"));
        assert!(!is_open_folder_link("halterio://open"));
        assert!(!is_open_folder_link("halterio://new-session"));
    }
}
