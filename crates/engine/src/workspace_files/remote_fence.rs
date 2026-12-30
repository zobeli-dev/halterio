//! What another device may reach through the workspace file RPCs (security
//! review 2026-11-26, A-01/A-02).
//!
//! A remote caller ([`halterio_rpc::Caller::is_remote`]: a signed-in device
//! over the account relay, or a device paired over Direct Link) gets the
//! chat's own folder and nothing around it:
//!
//! - **The folder itself** ([`RemoteFence::check_root`]) is never `/`, the
//!   home folder or a folder above it, a folder above or inside the engine's
//!   data folder (except where checkouts live: `scratch`, `worktrees`,
//!   `repos`), or one of the [`HOME_DENIED`] config folders.
//! - **An absolute path outside the folder** is read only when this chat's
//!   transcript names it (an agent's link or a file its tools read or wrote),
//!   and never inside a denied place ([`RemoteFence::denied`]). What came
//!   along from a session on another computer names nothing here
//!   ([`own_entries`]).
//! - Inside the folder, the readers already refuse symlinks, so a relative
//!   path can't leave it.
//!
//! This computer's own app ([`halterio_rpc::Caller::Local`]) and its agents
//! keep the old reach, including absolute-path links to any file.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use halterio_doc::{MessagePart, MessageRole, SessionMessageEntry};

use super::WorkspaceFilesError;
use crate::chat_continuation::carried::own_entries;

/// What under the home folder no remote caller reads or writes: credentials
/// and the configuration that runs code as the user.
pub(crate) const HOME_DENIED: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".claude",
    ".claude.json",
    ".codex",
    ".config",
    ".agents",
    ".aws",
    ".azure",
    ".kube",
    ".docker",
    ".netrc",
    ".git-credentials",
    ".gitconfig",
    ".npmrc",
    ".pypirc",
    ".zshrc",
    ".zshenv",
    ".zprofile",
    ".zlogin",
    ".zlogout",
    ".bashrc",
    ".bash_profile",
    ".bash_login",
    ".bash_logout",
    ".profile",
    ".kshrc",
    ".cshrc",
    ".tcshrc",
    "Library/Keychains",
    // Package-registry, secret-store and cloud tool credentials (LO-10).
    ".cargo/credentials",
    ".cargo/credentials.toml",
    ".local/share/keyrings",
    ".password-store",
    ".vault-token",
    ".terraform.d",
    ".gradle/gradle.properties",
    ".m2/settings.xml",
    ".m2/settings-security.xml",
    // Browser profiles: cookies, saved passwords, sessions. Linux browsers
    // under `.config` are already covered by it.
    "Library/Application Support/Google/Chrome",
    "Library/Application Support/Chromium",
    "Library/Application Support/Firefox",
    "Library/Application Support/Arc",
    "Library/Application Support/BraveSoftware",
    "Library/Application Support/Microsoft Edge",
    "Library/Application Support/Vivaldi",
    "Library/Application Support/com.operasoftware.Opera",
    "Library/Safari",
    "Library/Containers/com.apple.Safari",
    "Library/Cookies",
    ".mozilla",
    ".var/app",
    "snap/firefox",
    "snap/chromium",
    "AppData/Local/Google/Chrome",
    "AppData/Local/Chromium",
    "AppData/Local/Microsoft/Edge",
    "AppData/Local/BraveSoftware",
    "AppData/Local/Vivaldi",
    "AppData/Roaming/Mozilla",
    "AppData/Roaming/Opera Software",
    "AppData/Local/Packages/TheBrowserCompany.Arc_ttt1ap7aakyb4",
    "AppData/Local/Microsoft/Credentials",
    "AppData/Roaming/Microsoft/Credentials",
];

/// The engine data folders that hold checkouts, which a chat may work in.
const DATA_CHECKOUTS: &[&str] = &["scratch", "worktrees", "repos"];

/// The default data folder's name in the home folder; another engine's (a
/// test or dev profile) is fenced the same way.
const HOME_DATA_DIR: &str = ".halterio";

/// A chat's messages, from its live doc or its snapshot: where
/// [`RemoteFence::transcript_names`] looks for a path.
pub type TranscriptSource =
    Arc<dyn Fn(&str) -> Option<Vec<SessionMessageEntry>> + Send + Sync + 'static>;

#[derive(Clone)]
pub(crate) struct RemoteFence {
    data_dir: PathBuf,
    home: Option<PathBuf>,
}

impl RemoteFence {
    pub(crate) fn new(data_dir: &Path, home: Option<PathBuf>) -> Self {
        Self {
            data_dir: canonical(data_dir),
            home: home.as_deref().map(canonical),
        }
    }

    /// The fence for this host: its data folder and the user's home.
    pub(crate) fn for_host(data_dir: &Path) -> Self {
        Self::new(data_dir, crate::repos::session_home_dir().ok())
    }

    /// Whether a remote caller may never touch `path` (canonical: symlinks
    /// already resolved).
    pub(crate) fn denied(&self, path: &Path) -> bool {
        let path = canonical(path);
        if in_data_dir(&path, &self.data_dir) {
            return true;
        }
        let Some(home) = &self.home else {
            return false;
        };
        let Ok(rest) = path.strip_prefix(home) else {
            return false;
        };
        if in_data_dir(&path, &home.join(HOME_DATA_DIR)) {
            return true;
        }
        // Its own list, and the credential stores held runs can't read
        // either: one list of those for both (review F2-9).
        HOME_DENIED
            .iter()
            .chain(halterio_harness::sandbox::HOME_CREDENTIALS)
            .any(|denied| rest.starts_with(denied))
    }

    /// Refuse a chat folder that would open more than a project to a remote
    /// caller.
    pub(crate) fn check_root(&self, root: &Path) -> Result<(), WorkspaceFilesError> {
        let root = canonical(root);
        let above = |place: &Path| place.starts_with(&root);
        let too_wide = root.parent().is_none()
            || self.home.as_deref().is_some_and(above)
            || above(&self.data_dir)
            || self.denied(&root);
        if too_wide {
            return Err(WorkspaceFilesError::Authorization(
                "This session’s folder can only be browsed on its own computer".into(),
            ));
        }
        Ok(())
    }

    /// Refuse an absolute read outside the chat's folder unless the chat's
    /// own transcript names the file and it isn't in a denied place.
    /// `canonical` is the resolved file, `wire` the path as asked.
    pub(crate) fn check_outside_read(
        &self,
        canonical: &Path,
        wire: &str,
        transcript: Option<&[SessionMessageEntry]>,
    ) -> Result<(), WorkspaceFilesError> {
        if self.denied(canonical) {
            return Err(WorkspaceFilesError::Authorization(
                "That file can only be opened on its own computer".into(),
            ));
        }
        let named = transcript.map(own_entries).is_some_and(|entries| {
            transcript_names(entries, wire)
                || canonical
                    .to_str()
                    .is_some_and(|path| transcript_names(entries, path))
        });
        if !named {
            return Err(WorkspaceFilesError::Authorization(
                "Only files this session links can be opened from another device".into(),
            ));
        }
        Ok(())
    }
}

/// Whether `path` is in `data_dir` but not in one of its checkout folders.
fn in_data_dir(path: &Path, data_dir: &Path) -> bool {
    let Ok(rest) = path.strip_prefix(data_dir) else {
        return false;
    };
    !DATA_CHECKOUTS
        .iter()
        .any(|folder| rest.starts_with(folder) && rest != Path::new(folder))
}

/// `path` with symlinks resolved; for a path that doesn't exist yet, its
/// nearest existing folder resolved and the rest kept as written.
fn canonical(path: &Path) -> PathBuf {
    let mut rest = Vec::new();
    let mut at = path;
    loop {
        if let Ok(real) = std::fs::canonicalize(at) {
            return rest.iter().rev().fold(real, |path, name| path.join(name));
        }
        match (at.parent(), at.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_os_string());
                at = parent;
            }
            _ => return path.to_path_buf(),
        }
    }
}

/// Whether the agent named `path` in this transcript: in its own text (a
/// link) or in a tool call (a file it read, wrote or edited). What the
/// person typed doesn't count. On Windows the wire form `/C:/a/b` also
/// matches `C:\a\b` and `C:/a/b`.
pub(crate) fn transcript_names(entries: &[SessionMessageEntry], path: &str) -> bool {
    let forms = path_forms(path);
    let names = |text: &str| forms.iter().any(|form| names_whole(text, form));
    entries
        .iter()
        .filter(|entry| entry.role == MessageRole::Assistant)
        .flat_map(|entry| &entry.parts)
        .any(|part| match part {
            MessagePart::Text { text, .. } => names(text),
            MessagePart::Tool { call, .. } => {
                serde_json::to_value(call).is_ok_and(|call| strings(&call).any(|text| names(text)))
            }
            MessagePart::Image { path: p, .. }
            | MessagePart::Visual { path: p, .. }
            | MessagePart::HtmlPage { path: p, .. } => names(p),
            _ => false,
        })
}

/// Whether `text` holds `path` as a whole name: links sit inside prose and
/// markdown, so it's a substring, but one that ends where the path does
/// (`/a/b` isn't named by `/a/bc` or `/a/b.md`; a full stop after it is
/// fine).
fn names_whole(text: &str, path: &str) -> bool {
    if path.is_empty() {
        return false;
    }
    let path_char = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '/' | '\\' | '~');
    text.match_indices(path).any(|(at, _)| {
        let mut after = text[at + path.len()..].chars();
        match after.next() {
            None => true,
            Some('.') => !after.next().is_some_and(path_char),
            Some(c) => !path_char(c),
        }
    })
}

/// A path as an agent might have written it.
fn path_forms(path: &str) -> Vec<String> {
    let mut forms = vec![path.to_string()];
    if let Some(rest) = path.strip_prefix('/')
        && rest.as_bytes().get(1) == Some(&b':')
        && rest.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
    {
        forms.push(rest.to_string());
        forms.push(rest.replace('/', "\\"));
    }
    if let Some(native) = path.strip_prefix(r"\\?\") {
        forms.push(native.to_string());
        forms.push(native.replace('\\', "/"));
    }
    forms
}

fn strings(value: &serde_json::Value) -> Box<dyn Iterator<Item = &str> + '_> {
    match value {
        serde_json::Value::String(text) => Box::new(std::iter::once(text.as_str())),
        serde_json::Value::Array(items) => Box::new(items.iter().flat_map(strings)),
        serde_json::Value::Object(map) => Box::new(map.values().flat_map(strings)),
        _ => Box::new(std::iter::empty()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fence() -> (tempfile::TempDir, RemoteFence) {
        let home = tempfile::tempdir().unwrap();
        let data = home.path().join(".halterio");
        for dir in [
            "scratch/2026-11-26-abc",
            "worktrees/w",
            "repos/r",
            "remote",
            "profiles/local",
        ] {
            std::fs::create_dir_all(data.join(dir)).unwrap();
        }
        for dir in [".ssh", ".claude", "proj/src", ".config/gh"] {
            std::fs::create_dir_all(home.path().join(dir)).unwrap();
        }
        let fence = RemoteFence::new(&data, Some(home.path().to_path_buf()));
        (home, fence)
    }

    #[test]
    fn the_data_folder_and_config_folders_are_denied() {
        let (home, fence) = fence();
        let h = home.path();
        for denied in [
            ".halterio/session.json",
            ".halterio/ipc-token",
            ".halterio/ipc/ipc-token",
            // F2-9: the held runs' credential list counts here too.
            ".pgpass",
            ".wrangler/config/default.toml",
            ".railway/config.json",
            ".halterio/remote/settings.json",
            ".halterio/profiles/local/project-variables.json",
            ".halterio/notify-hook.json",
            ".halterio/scratch",
            ".ssh/id_ed25519",
            ".claude/.credentials.json",
            ".claude.json",
            ".config/gh/hosts.yml",
            ".zshrc",
            ".cargo/credentials.toml",
            ".local/share/keyrings/login.keyring",
            ".password-store/bank.gpg",
            ".vault-token",
            ".terraform.d/credentials.tfrc.json",
            ".gradle/gradle.properties",
            ".m2/settings.xml",
            ".kube/config",
            ".docker/config.json",
            ".netrc",
            ".npmrc",
            ".pypirc",
            "Library/Application Support/Google/Chrome/Default/Cookies",
            "Library/Application Support/Firefox/Profiles/x/key4.db",
            "Library/Application Support/Arc/User Data/Default/Login Data",
            "Library/Application Support/BraveSoftware/Brave-Browser/Default",
            "Library/Application Support/Microsoft Edge/Default",
            "Library/Safari/History.db",
            ".mozilla/firefox/x/logins.json",
            "AppData/Local/Google/Chrome/User Data/Default/Login Data",
            "AppData/Roaming/Mozilla/Firefox/Profiles/x/key4.db",
        ] {
            assert!(fence.denied(&h.join(denied)), "{denied}");
        }
        for allowed in [
            ".halterio/scratch/2026-11-26-abc/notes.md",
            ".halterio/worktrees/w/src/main.rs",
            ".halterio/repos/r/README.md",
            "proj/src/main.rs",
            "proj/.zshrc",
            ".sshx",
        ] {
            assert!(!fence.denied(&h.join(allowed)), "{allowed}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_into_a_denied_place_is_denied() {
        let (home, fence) = fence();
        let link = home.path().join("proj/keys");
        std::os::unix::fs::symlink(home.path().join(".ssh"), &link).unwrap();
        assert!(fence.denied(&link));
        assert!(fence.check_root(&link).is_err());
    }

    #[test]
    fn a_chat_folder_is_never_the_disk_the_home_or_the_data_folder() {
        let (home, fence) = fence();
        let h = home.path();
        for wide in [
            PathBuf::from("/"),
            h.to_path_buf(),
            h.parent().unwrap().to_path_buf(),
            h.join(".halterio"),
            h.join(".halterio/remote"),
            h.join(".ssh"),
            h.join(".config/gh"),
        ] {
            assert!(fence.check_root(&wide).is_err(), "{}", wide.display());
        }
        for project in [
            h.join("proj"),
            h.join(".halterio/scratch/2026-11-26-abc"),
            h.join(".halterio/worktrees/w"),
        ] {
            assert!(fence.check_root(&project).is_ok(), "{}", project.display());
        }
    }

    fn said(role: MessageRole, part: MessagePart) -> SessionMessageEntry {
        SessionMessageEntry {
            id: "m".into(),
            role,
            parts: vec![part],
            created_at: 0,
            device_id: "host".into(),
            status: None,
            continuation_of: None,
            duration_ms: None,
        }
    }

    #[test]
    fn only_what_the_agent_named_counts() {
        let text = |text: &str| MessagePart::Text {
            id: "t".into(),
            text: text.into(),
        };
        let entries = vec![
            said(
                MessageRole::Assistant,
                text("Wrote [the notes](/Users/x/notes/today.md) and C:\\Users\\x\\a.txt."),
            ),
            said(MessageRole::User, text("now open /Users/x/secret.txt")),
        ];
        assert!(transcript_names(&entries, "/Users/x/notes/today.md"));
        assert!(transcript_names(&entries, "/C:/Users/x/a.txt"));
        assert!(!transcript_names(&entries, "/Users/x/secret.txt"));
        assert!(!transcript_names(&entries, "/Users/x/notes/other.md"));
        assert!(!transcript_names(&entries, "/Users/x/notes/today"));
        assert!(!transcript_names(&entries, "/Users/x/notes"));
        let read = said(
            MessageRole::Assistant,
            MessagePart::Tool {
                id: "t".into(),
                call: serde_json::from_value(serde_json::json!({
                    "kind": "readFile", "path": "/etc/hosts"
                }))
                .unwrap(),
                is_error: false,
                resolved: true,
                output: None,
                diff: None,
                output_ref: None,
                output_bytes: None,
                diff_ref: None,
                diff_stats: None,
                subagent_ref: None,
                subagent_status: None,
                subagent_tail: None,
            },
        );
        assert!(transcript_names(&[read], "/etc/hosts"));
    }
}

#[cfg(test)]
mod files_tests {
    use halterio_proto::{ReadWorkspaceFileRequest, WorkspaceTarget};
    use halterio_rpc::{Caller, with_caller};

    use super::super::WorkspaceFiles;
    use super::*;
    use crate::{Repos, WorkspaceHost};

    struct Rig {
        _dir: tempfile::TempDir,
        home: PathBuf,
        files: WorkspaceFiles,
    }

    /// A host whose home holds a project, a key and notes outside it, and
    /// whose chat `proj` works in the project and `home` in the home folder
    /// (an old projectless chat).
    fn rig(linked: &'static [&'static str]) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(dir.path()).unwrap().join("home");
        // Agent links use ordinary drive paths, without a verbatim prefix.
        #[cfg(windows)]
        let home = dunce::simplified(&home).to_path_buf();
        for (path, text) in [
            ("proj/README.md", "readme"),
            ("notes/today.md", "notes"),
            ("notes/private.md", "private"),
            (".ssh/id_ed25519", "key"),
            (".halterio/session.json", "{}"),
        ] {
            let path = home.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let host = WorkspaceHost::open(
            Arc::new(halterio_sync::DocsStore::open(&dir.path().join("docs")).unwrap()),
            crate::workspace_host::WorkspaceHostConfig {
                device_id: "host".into(),
                device_name: "Host".into(),
                platform: "macos".into(),
                org_id: "org".into(),
                user_id: "user".into(),
                edge: None,
                local_only: true,
            },
        )
        .unwrap();
        let cwd = |p: &Path| Some(p.to_string_lossy().into_owned());
        host.create_chat("proj", None, Some("host"), None, cwd(&home.join("proj")))
            .unwrap();
        host.create_chat("home", None, Some("host"), None, cwd(&home))
            .unwrap();
        let repos = Repos::new(&home.join(".halterio"), "host");
        let files = WorkspaceFiles::new(repos, host, "host").with_fence_home(&home);
        let link_home = home.to_string_lossy().replace('\\', "/");
        files.set_transcript_source(Arc::new(move |chat_id: &str| {
            (chat_id == "proj").then(|| {
                let text = linked
                    .iter()
                    .map(|path| format!("See {link_home}/{path}."))
                    .collect::<Vec<_>>()
                    .join("\n");
                vec![SessionMessageEntry {
                    id: "m".into(),
                    role: MessageRole::Assistant,
                    parts: vec![MessagePart::Text {
                        id: "t".into(),
                        text,
                    }],
                    created_at: 0,
                    device_id: "host".into(),
                    status: None,
                    continuation_of: None,
                    duration_ms: None,
                }]
            })
        }));
        Rig {
            _dir: dir,
            home,
            files,
        }
    }

    async fn read(rig: &Rig, caller: Caller, chat: &str, path: &str) -> Result<String, String> {
        let request = ReadWorkspaceFileRequest {
            target: WorkspaceTarget {
                chat_id: Some(chat.into()),
                space_id: None,
                checkout_path: None,
            },
            path: path.into(),
        };
        with_caller(caller, rig.files.read_file(request))
            .await
            .map(|file| file.text.unwrap_or_default())
            .map_err(|error| error.to_string())
    }

    fn abs(rig: &Rig, path: &str) -> String {
        let native = rig.home.join(path);
        // The workspace file RPC takes /C:/... for a Windows drive path.
        #[cfg(windows)]
        return format!("/{}", native.to_string_lossy().replace('\\', "/"));
        #[cfg(not(windows))]
        native.to_string_lossy().into_owned()
    }

    fn remote() -> [Caller; 2] {
        [
            Caller::Peer,
            Caller::DirectLink {
                device_id: "phone".into(),
            },
        ]
    }

    #[tokio::test]
    async fn this_computer_reads_any_absolute_path() {
        let rig = rig(&[]);
        for path in [
            ".ssh/id_ed25519",
            "notes/private.md",
            ".halterio/session.json",
        ] {
            assert!(
                read(&rig, Caller::Local, "proj", &abs(&rig, path))
                    .await
                    .is_ok(),
                "{path}"
            );
        }
        assert_eq!(
            read(&rig, Caller::Local, "home", ".ssh/id_ed25519")
                .await
                .unwrap(),
            "key"
        );
    }

    #[tokio::test]
    async fn another_device_reads_the_folder_and_what_the_agent_linked() {
        let rig = rig(&[
            "notes/today.md",
            ".ssh/id_ed25519",
            ".halterio/session.json",
        ]);
        for caller in remote() {
            assert_eq!(
                read(&rig, caller.clone(), "proj", "README.md")
                    .await
                    .unwrap(),
                "readme"
            );
            let inside = abs(&rig, "proj/README.md");
            assert_eq!(
                read(&rig, caller.clone(), "proj", &inside).await.unwrap(),
                "readme"
            );
            let linked = abs(&rig, "notes/today.md");
            assert_eq!(
                read(&rig, caller.clone(), "proj", &linked).await.unwrap(),
                "notes"
            );
            // Not linked, or linked but where credentials live.
            for path in [
                "notes/private.md",
                ".ssh/id_ed25519",
                ".halterio/session.json",
            ] {
                let error = read(&rig, caller.clone(), "proj", &abs(&rig, path))
                    .await
                    .unwrap_err();
                assert!(
                    error.contains("own computer") || error.contains("links"),
                    "{path}: {error}"
                );
            }
        }
    }

    /// DAN-130: a conversation from another computer names that computer's
    /// files. Only what the agent linked here, after the seam, counts.
    #[test]
    fn what_came_from_another_computer_names_nothing_here() {
        let dir = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(dir.path()).unwrap();
        let fence = RemoteFence::new(&home.join(".halterio"), Some(home.clone()));
        let file = home.join("notes.md");
        std::fs::write(&file, "notes").unwrap();
        let path = file.to_string_lossy().into_owned();
        let said = |id: &str, role, part| SessionMessageEntry {
            id: id.into(),
            role,
            parts: vec![part],
            created_at: 0,
            device_id: "host".into(),
            status: None,
            continuation_of: None,
            duration_ms: None,
        };
        let link = |id: &str| {
            let text = MessagePart::Text {
                id: "t".into(),
                text: format!("See {path}."),
            };
            said(id, MessageRole::Assistant, text)
        };
        let seam: MessagePart = serde_json::from_value(serde_json::json!({
            "kind": "fork",
            "id": "seam",
            "sourceChatId": "there",
            "sourceTitle": "There",
            "seam": {
                "kind": "continued",
                "resume": "summary",
                "origin": {
                    "deviceId": "mini",
                    "deviceName": "Mac mini",
                    "root": "/w",
                    "cwd": "/w",
                    "commit": "0",
                },
            },
        }))
        .unwrap();
        let mut entries = vec![link("a1"), said("seam", MessageRole::System, seam)];
        let check = |entries: &[SessionMessageEntry]| {
            fence.check_outside_read(&file, &path, Some(entries)).is_ok()
        };
        assert!(check(&entries[..1]), "an ordinary link does");
        assert!(!check(&entries));
        entries.push(link("a2"));
        assert!(check(&entries));
    }

    #[tokio::test]
    async fn another_device_never_browses_a_home_folder_chat() {
        let rig = rig(&[]);
        for caller in remote() {
            let error = read(&rig, caller.clone(), "home", ".ssh/id_ed25519")
                .await
                .unwrap_err();
            assert!(error.contains("own computer"), "{error}");
            assert!(read(&rig, caller, "home", "notes/today.md").await.is_err());
        }
    }
}
