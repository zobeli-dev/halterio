//! IM37: Settings → Skills. Install a skill once, for every agent, on one
//! computer.
//!
//! Every agent Halterio runs reads `~/.agents/skills` (each harness lists
//! `.agents/skills` among its roots in `halterio_harness::skills`), so an
//! install is a copy into `~/.agents/skills/<name>`. This module lists the
//! skills each agent sees outside a project, fetches one from a local folder
//! or a Git URL (with an optional subfolder), and installs, updates and
//! removes the ones it installed. Those carry a marker file, [`MARKER`]; any
//! other skill is read-only here.
//!
//! A skill is text and scripts from somewhere else, so:
//!
//! - nothing in it runs while it is fetched or installed. Git clones with no
//!   hooks (an empty `core.hooksPath` and no templates), no submodules, no
//!   symlinks, no LFS smudge and only the `https`, `ssh` and `file`
//!   transports; `ext::` and other remote helpers are refused;
//! - only regular files are copied: symlinks, special files and `.git` stay
//!   behind, with limits on the file count, the size and the depth;
//! - a name becomes a folder only after [`check_name`]: no separators, no
//!   `..`, no leading dot, no Windows device names;
//! - the person reads `SKILL.md` before it is installed: [`preview`] answers
//!   it with the fetched commit, and an install from Git refuses a different
//!   commit than the one previewed.
//!
//! Nothing here runs at startup or polls: every call is on demand, its file
//! work on the blocking pool.

use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Utc};
use halterio_proto::HarnessId;
use halterio_rpc::{RpcError, RpcReply, methods};
use serde::{Deserialize, Serialize};

/// Where installs go, under the home folder.
pub const INSTALL_DIR: &str = ".agents/skills";
/// The file that marks a skill this page installed, inside its folder.
pub const MARKER: &str = ".halterio-skill.json";
/// Scratch folders for an install on its way in, next to the install folder
/// (so the final move is a rename on one file system) and outside it (so no
/// agent discovers a half-copied skill).
const STAGING_DIR: &str = ".halterio-skills-staging";

const MAX_FILES: usize = 1000;
const MAX_BYTES: u64 = 20 * 1024 * 1024;
const MAX_DEPTH: usize = 12;
const MAX_NAME: usize = 64;
/// How much of `SKILL.md` the preview shows.
const PREVIEW_BYTES: usize = 64 * 1024;
pub(crate) const CLONE_TIMEOUT: Duration = Duration::from_secs(120);

/// The agents a person can pick; each reads `~/.agents/skills`.
pub const AGENTS: [HarnessId; 11] = [
    HarnessId::ClaudeCode,
    HarnessId::Codex,
    HarnessId::Cursor,
    HarnessId::Devin,
    HarnessId::Grok,
    HarnessId::Hermes,
    HarnessId::Pi,
    HarnessId::Opencode,
    HarnessId::Antigravity,
    HarnessId::Copilot,
    HarnessId::OhMyPi,
];

/// Where a skill comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SkillSource {
    /// A folder on the computer that installs it, holding `SKILL.md`.
    Folder { path: String },
    /// A Git repository; `subfolder` is the skill's folder inside it.
    Git {
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subfolder: Option<String>,
    },
}

impl SkillSource {
    /// What a person typed: an address Git understands is a repository,
    /// anything else a folder.
    pub fn from_input(input: &str, subfolder: &str) -> Self {
        let input = input.trim();
        let subfolder = subfolder.trim().trim_matches('/');
        if looks_like_git_url(input) {
            SkillSource::Git {
                url: input.to_owned(),
                subfolder: (!subfolder.is_empty()).then(|| subfolder.to_owned()),
            }
        } else {
            SkillSource::Folder {
                path: input.to_owned(),
            }
        }
    }

    /// One line for a row: the folder, or the address and subfolder.
    pub fn label(&self) -> String {
        match self {
            SkillSource::Folder { path } => path.clone(),
            SkillSource::Git {
                url,
                subfolder: Some(subfolder),
            } => format!("{url} › {subfolder}"),
            SkillSource::Git { url, .. } => url.clone(),
        }
    }
}

fn looks_like_git_url(input: &str) -> bool {
    input.contains("://") || scp_like(input)
}

/// `git@github.com:owner/repo.git`: a user, a host, a colon, before any slash.
fn scp_like(input: &str) -> bool {
    let Some((head, _)) = input.split_once(':') else {
        return false;
    };
    head.contains('@') && !head.contains('/') && !head.contains('\\')
}

/// What [`MARKER`] records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedSkill {
    pub source: SkillSource,
    pub installed_at: DateTime<Utc>,
    /// The commit installed from Git.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
}

/// One skill an agent sees outside any project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GlobalSkill {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// The skill's folder (or its file, for a one-file command).
    pub dir: String,
    /// Its `SKILL.md` (or `.md` file).
    pub file: String,
    /// The agents that see it, in [`AGENTS`] order.
    pub agents: Vec<HarnessId>,
    /// Set when this page installed it; only those can be updated or removed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed: Option<ManagedSkill>,
}

/// `ListGlobalSkills` and what every change answers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillsSnapshot {
    /// `~/.agents/skills` on that computer.
    pub install_root: String,
    pub skills: Vec<GlobalSkill>,
}

/// What an install of a previewed skill would do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PreviewStatus {
    /// Nothing has that name yet.
    New,
    /// This page installed one with that name: installing updates it.
    Update,
    /// Installed from the same commit already.
    UpToDate,
    /// This page installed one with that name from another source; it is
    /// removed first, never replaced by what was previewed here.
    OtherSource,
    /// Another skill has that folder; it isn't this page's to replace.
    Taken,
}

/// `PreviewSkill`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillPreview {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// `SKILL.md`, the first [`PREVIEW_BYTES`] of it.
    pub text: String,
    #[serde(default)]
    pub truncated: bool,
    /// Files that would be copied, and their size.
    pub files: usize,
    pub bytes: u64,
    /// Files an agent could run (executable, or a script by extension).
    #[serde(default)]
    pub scripts: Vec<String>,
    /// What was left out: symlinks and special files.
    #[serde(default)]
    pub skipped: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    pub status: PreviewStatus,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SourceParams {
    source: SkillSource,
    #[serde(default)]
    expected_commit: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NameParams {
    name: String,
    #[serde(default)]
    expected_commit: Option<String>,
    /// The source the person previewed; an update refuses any other.
    #[serde(default)]
    source: Option<SkillSource>,
}

pub(crate) fn handles(method: &str) -> bool {
    matches!(
        method,
        methods::LIST_GLOBAL_SKILLS
            | methods::PREVIEW_SKILL
            | methods::INSTALL_SKILL
            | methods::UPDATE_SKILL
            | methods::REMOVE_SKILL
    )
}

/// Fetching runs Git and reads any folder; installing writes into the home
/// folder. A paired device does that over Direct Link with the `admin`
/// scope; the account relay, whose frames the edge can read, never does.
pub(crate) fn refused_over_relay(method: &str) -> bool {
    handles(method) && method != methods::LIST_GLOBAL_SKILLS
}

pub(crate) const RELAY_REFUSAL: &str = "Skills are installed on another computer only over \
     Direct Link. Pair with it in Settings → Remote access, or install the skill on that computer.";

/// Serialize changes: two installs of one name must not both pass the check.
static CHANGES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(crate) async fn dispatch(method: &str, params: serde_json::Value) -> Result<RpcReply, RpcError> {
    dispatch_in(&crate::repos::home_dir(), method, params).await
}

/// [`dispatch`] for the home folder `home`.
pub async fn dispatch_in(
    home: &Path,
    method: &str,
    params: serde_json::Value,
) -> Result<RpcReply, RpcError> {
    let parse = |params: serde_json::Value| {
        serde_json::from_value::<SourceParams>(params)
            .map_err(|error| RpcError::BadParams(error.to_string()))
    };
    let parse_name = |params: serde_json::Value| {
        serde_json::from_value::<NameParams>(params)
            .map_err(|error| RpcError::BadParams(error.to_string()))
    };
    let failed = RpcError::Failed;
    match method {
        methods::LIST_GLOBAL_SKILLS => RpcReply::value(&list(home).await.map_err(failed)?),
        methods::PREVIEW_SKILL => {
            let p = parse(params)?;
            RpcReply::value(&preview(home, &p.source).await.map_err(failed)?)
        }
        methods::INSTALL_SKILL => {
            let p = parse(params)?;
            RpcReply::value(
                &install(home, &p.source, p.expected_commit.as_deref())
                    .await
                    .map_err(failed)?,
            )
        }
        methods::UPDATE_SKILL => {
            let p = parse_name(params)?;
            RpcReply::value(
                &update(home, &p.name, p.source.as_ref(), p.expected_commit.as_deref())
                    .await
                    .map_err(failed)?,
            )
        }
        methods::REMOVE_SKILL => {
            let p = parse_name(params)?;
            RpcReply::value(&remove(home, &p.name).await.map_err(failed)?)
        }
        _ => Err(RpcError::UnknownMethod(method.to_owned())),
    }
}

/// The folder installs go to.
pub fn install_root(home: &Path) -> PathBuf {
    home.join(INSTALL_DIR)
}

/// Whether `name` may be a folder in [`install_root`]: 1 to 64 ASCII
/// letters, digits, `-`, `_` and `.`, starting with a letter or digit, not
/// ending with a dot, and not a Windows device name.
pub fn check_name(name: &str) -> Result<(), String> {
    let valid_chars = name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    let starts = name.chars().next().is_some_and(|c| c.is_ascii_alphanumeric());
    let stem = name.split('.').next().unwrap_or_default().to_ascii_lowercase();
    let device = matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
        || ((stem.starts_with("com") || stem.starts_with("lpt"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit());
    if name.is_empty()
        || name.len() > MAX_NAME
        || !valid_chars
        || !starts
        || name.ends_with('.')
        || device
    {
        return Err(format!(
            "“{name}” can’t be a skill’s folder name. A skill’s name uses up to 64 letters, digits, \
             ‘-’, ‘_’ and ‘.’, and starts with a letter or digit."
        ));
    }
    Ok(())
}

/// A relative path inside a repository: no root, no `..`, nothing empty.
fn check_subfolder(subfolder: &str) -> Result<PathBuf, String> {
    let path = Path::new(subfolder);
    let mut clean = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            _ => {
                return Err(format!(
                    "“{subfolder}” isn’t a folder inside the repository."
                ));
            }
        }
    }
    if clean.as_os_str().is_empty() {
        return Err("Name the skill’s folder inside the repository, or leave it empty.".into());
    }
    Ok(clean)
}

/// The addresses Git may fetch from: `https://`, `ssh://`, `file://` and
/// `user@host:path`. Never an option, a remote helper (`ext::…`) or plain
/// `http://`.
pub fn check_git_url(url: &str) -> Result<(), String> {
    let lower = url.to_ascii_lowercase();
    if url.is_empty()
        || url.starts_with('-')
        || url.contains("::")
        || url.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err("That isn’t a Git address Halterio can fetch from.".into());
    }
    if lower.starts_with("http://") {
        return Err("Use the repository’s https:// address.".into());
    }
    if carries_credentials(&lower) {
        // It would be stored in the marker, listed to other computers and
        // logged; Git signs in with its credential helper or an ssh key.
        return Err(
            "Leave the sign-in out of the address. Git on this computer signs in with its \
             credential helper or an ssh key."
                .into(),
        );
    }
    if lower.starts_with("https://")
        || lower.starts_with("ssh://")
        || lower.starts_with("file://")
        || scp_like(url)
    {
        return Ok(());
    }
    Err("Use an https://, ssh:// or git@host:path address.".into())
}

/// Whether a `scheme://` address carries a password, or (for `https://`)
/// any user part, which is how a token is usually written into one.
fn carries_credentials(lower: &str) -> bool {
    let Some((scheme, rest)) = lower.split_once("://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let Some((user, _)) = authority.rsplit_once('@') else {
        return false;
    };
    user.contains(':') || scheme == "https"
}

/// A folder name from a repository address: `…/review-skills.git` →
/// `review-skills`. What `SKILL.md` without a name falls back to.
fn repo_folder_name(url: &str) -> String {
    let tail = url
        .trim_end_matches('/')
        .rsplit(['/', ':'])
        .next()
        .unwrap_or_default();
    let tail = tail.strip_suffix(".git").unwrap_or(tail);
    let clean: String = tail
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let clean = clean.trim_matches(['-', '.']).to_owned();
    if clean.is_empty() { "skill".into() } else { clean }
}

/// Expand a leading `~/` against `home`.
fn expand_home(home: &Path, path: &str) -> PathBuf {
    match path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
        Some(rest) => home.join(rest),
        None if path == "~" => home.to_path_buf(),
        None => PathBuf::from(path),
    }
}

/// A skill fetched into a scratch folder (Git) or found in place (a folder).
struct Fetched {
    /// Keeps the clone until the copy is done.
    _scratch: Option<tempfile::TempDir>,
    dir: PathBuf,
    commit: Option<String>,
}

/// One file to copy.
struct Entry {
    relative: PathBuf,
    executable: bool,
}

/// What [`scan`] found.
struct Tree {
    files: Vec<Entry>,
    bytes: u64,
    skipped: usize,
}

impl Tree {
    fn scripts(&self) -> Vec<String> {
        const SCRIPT_EXTENSIONS: [&str; 12] = [
            "sh", "bash", "zsh", "fish", "py", "rb", "pl", "js", "mjs", "ts", "ps1", "bat",
        ];
        self.files
            .iter()
            .filter(|entry| {
                entry.executable
                    || entry
                        .relative
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| SCRIPT_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
            })
            .map(|entry| entry.relative.to_string_lossy().replace('\\', "/"))
            .collect()
    }
}

async fn fetch(home: &Path, source: &SkillSource) -> Result<Fetched, String> {
    match source {
        SkillSource::Folder { path } => {
            let path = path.trim();
            if path.is_empty() {
                return Err("Choose the skill’s folder, or paste a Git address.".into());
            }
            let path = expand_home(home, path);
            if !path.is_absolute() {
                return Err("Give the skill’s folder as a full path, like ~/skills/review.".into());
            }
            let dir = std::fs::canonicalize(&path)
                .map_err(|_| format!("There’s no folder at {}.", path.display()))?;
            if !dir.is_dir() {
                return Err(format!("{} isn’t a folder.", path.display()));
            }
            Ok(Fetched {
                _scratch: None,
                dir,
                commit: None,
            })
        }
        SkillSource::Git { url, subfolder } => {
            let url = url.trim();
            check_git_url(url)?;
            let subfolder = subfolder
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(check_subfolder)
                .transpose()?;
            let scratch = tempfile::Builder::new()
                .prefix("halterio-skill-")
                .tempdir()
                .map_err(|error| io_failure("make a scratch folder", error))?;
            // The clone's folder name is what a SKILL.md without a name
            // falls back to. The empty hooks folder is a sibling of the
            // clone's parent, never inside or equal to the checkout.
            let checkout = scratch.path().join("checkout").join(repo_folder_name(url));
            let hooks = scratch.path().join("hooks");
            std::fs::create_dir_all(&hooks).map_err(|error| io_failure("make a scratch folder", error))?;
            clone(url, &checkout, &hooks).await?;
            let commit = git_head(&checkout).await;
            let root = std::fs::canonicalize(&checkout)
                .map_err(|error| io_failure("read the repository", error))?;
            let dir = match &subfolder {
                Some(subfolder) => {
                    let dir = std::fs::canonicalize(root.join(subfolder)).map_err(|_| {
                        format!(
                            "The repository has no folder “{}”.",
                            subfolder.display()
                        )
                    })?;
                    if !dir.starts_with(&root) || !dir.is_dir() {
                        return Err(format!(
                            "The repository has no folder “{}”.",
                            subfolder.display()
                        ));
                    }
                    dir
                }
                None => root,
            };
            Ok(Fetched {
                _scratch: Some(scratch),
                dir,
                commit,
            })
        }
    }
}

fn io_failure(action: &str, error: std::io::Error) -> String {
    tracing::warn!(%error, action, "skills manager");
    format!("Halterio couldn’t {action} ({error}).")
}

/// `git clone` with nothing from the repository allowed to run.
async fn clone(url: &str, dest: &Path, hooks: &Path) -> Result<(), String> {
    let mut command = tokio::process::Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.as_std_mut().creation_flags(0x08000000);
    }
    command
        .arg("-c")
        .arg(format!("core.hooksPath={}", hooks.display()))
        .args([
            "-c",
            "core.symlinks=false",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "submodule.recurse=false",
            "-c",
            "protocol.ext.allow=never",
            "-c",
            "filter.lfs.smudge=",
            "-c",
            "filter.lfs.process=",
            "-c",
            "filter.lfs.required=false",
            "clone",
            "--depth",
            "1",
            "--no-recurse-submodules",
            "--template=",
            "--quiet",
            "--",
            url,
        ])
        .arg(dest)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ALLOW_PROTOCOL", "https:ssh:file")
        .env("GIT_LFS_SKIP_SMUDGE", "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    if std::env::var_os("GIT_SSH_COMMAND").is_none()
        && std::env::var_os("GIT_SSH").is_none()
        && !ssh_command_configured(hooks).await
    {
        // No host-key or passphrase prompt nobody can answer. The person's
        // own `core.sshCommand` wins: the variable would override it.
        command.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
    }
    let child = command.spawn().map_err(|error| {
        tracing::warn!(%error, "skills manager: git didn't start");
        "Halterio couldn’t run Git on this computer. Install Git, then try again.".to_string()
    })?;
    let output = match tokio::time::timeout(CLONE_TIMEOUT, child.wait_with_output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => return Err(io_failure("run Git", error)),
        Err(_) => {
            return Err(
                "Fetching the repository took longer than two minutes. Try again, or install from \
                 a folder."
                    .into(),
            );
        }
    };
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    tracing::warn!(%url, stderr = %stderr.trim(), "skills manager: git clone failed");
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("not found")
        || lower.contains("does not exist")
        || lower.contains("could not read from remote")
        || lower.contains("authentication")
        || lower.contains("could not read username")
    {
        return Err(
            "Git couldn’t fetch that repository. Check the address, and that Git on this computer \
             can reach it."
                .into(),
        );
    }
    Err("Git couldn’t fetch that repository. Details are in Halterio’s log.".into())
}

/// Whether the person's Git configuration (system or global) sets
/// `core.sshCommand`. Asked from the empty scratch folder `outside`, with
/// discovery stopped there, so no repository's own config is read.
async fn ssh_command_configured(outside: &Path) -> bool {
    ssh_command_configured_by(ssh_config_query(outside)).await
}

fn ssh_config_query(outside: &Path) -> tokio::process::Command {
    let mut command = tokio::process::Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.as_std_mut().creation_flags(0x08000000);
    }
    command
        .args(["config", "--get", "core.sshCommand"])
        .current_dir(outside)
        // Discovery never climbs into a ceiling, so the parent stops it.
        .env("GIT_CEILING_DIRECTORIES", outside.parent().unwrap_or(outside))
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    command
}

async fn ssh_command_configured_by(mut query: tokio::process::Command) -> bool {
    query.output().await.is_ok_and(|output| {
        output.status.success() && !String::from_utf8_lossy(&output.stdout).trim().is_empty()
    })
}

async fn git_head(checkout: &Path) -> Option<String> {
    let mut command = tokio::process::Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.as_std_mut().creation_flags(0x08000000);
    }
    let output = command
        .arg("-C")
        .arg(checkout)
        .args(["rev-parse", "HEAD"])
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .ok()?;
    let head = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (output.status.success() && !head.is_empty()).then_some(head)
}

/// Every regular file under `dir`, without following a symlink, within the
/// limits. `.git` and a marker the source carries stay behind.
fn scan(dir: &Path) -> Result<Tree, String> {
    let mut tree = Tree {
        files: Vec::new(),
        bytes: 0,
        skipped: 0,
    };
    let mut pending = vec![(PathBuf::new(), 0usize)];
    while let Some((relative, depth)) = pending.pop() {
        let entries = std::fs::read_dir(dir.join(&relative))
            .map_err(|error| io_failure("read the skill’s folder", error))?;
        let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let name = entry.file_name();
            let child = relative.join(&name);
            // `DirEntry::file_type` doesn't follow a symlink.
            let Ok(kind) = entry.file_type() else {
                tree.skipped += 1;
                continue;
            };
            if kind.is_dir() {
                if name == ".git" {
                    continue;
                }
                if depth + 1 > MAX_DEPTH {
                    return Err("The skill’s folders nest too deeply to install.".into());
                }
                pending.push((child, depth + 1));
            } else if kind.is_file() {
                if depth == 0 && name == MARKER {
                    continue;
                }
                let metadata = entry
                    .metadata()
                    .map_err(|error| io_failure("read the skill’s folder", error))?;
                tree.bytes += metadata.len();
                if tree.files.len() >= MAX_FILES || tree.bytes > MAX_BYTES {
                    return Err(format!(
                        "The skill is too big to install: Halterio copies at most {MAX_FILES} files \
                         and {} MB.",
                        MAX_BYTES / (1024 * 1024)
                    ));
                }
                tree.files.push(Entry {
                    relative: child,
                    executable: executable(&metadata),
                });
            } else {
                // Symlinks, pipes, sockets, devices.
                tree.skipped += 1;
            }
        }
    }
    tree.files.sort_by(|a, b| a.relative.cmp(&b.relative));
    Ok(tree)
}

#[cfg(unix)]
fn executable(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn executable(_: &std::fs::Metadata) -> bool {
    false
}

/// The skill in `dir`: its `SKILL.md`, read as discovery reads it, and its
/// name checked as a folder name.
fn read_skill(dir: &Path, tree: &Tree) -> Result<halterio_proto::invocation::Skill, String> {
    if !tree.files.iter().any(|entry| entry.relative == Path::new("SKILL.md")) {
        return Err("That folder has no SKILL.md, so it isn’t a skill.".into());
    }
    // Discovery reads every SKILL.md below a root, so a nested one would be
    // a second skill nobody was shown, able to take another skill's name.
    if let Some(nested) = tree.files.iter().find(|entry| {
        entry.relative.parent().is_some_and(|parent| !parent.as_os_str().is_empty())
            && entry
                .relative
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("SKILL.md"))
    }) {
        return Err(format!(
            "It holds another skill in {}. Install each skill from its own folder.",
            nested.relative.to_string_lossy().replace('\\', "/")
        ));
    }
    let skill = halterio_harness::read_skill_file(&dir.join("SKILL.md"))
        .map_err(|error| io_failure("read SKILL.md", std::io::Error::other(error.to_string())))?
        .ok_or_else(|| {
            "Its SKILL.md can’t be read as a skill: check that its front matter is valid YAML \
             between --- lines, with a name agents can use, and that it is under 256 KB."
                .to_string()
        })?;
    check_name(&skill.name)?;
    Ok(skill)
}

fn read_marker(dir: &Path) -> Option<ManagedSkill> {
    let metadata = std::fs::symlink_metadata(dir.join(MARKER)).ok()?;
    if !metadata.is_file() || metadata.len() > 64 * 1024 {
        return None;
    }
    serde_json::from_slice(&std::fs::read(dir.join(MARKER)).ok()?).ok()
}

/// The installed skill `name`, when this page installed it.
fn managed_dir(root: &Path, name: &str) -> Result<(PathBuf, ManagedSkill), String> {
    check_name(name)?;
    let dir = root.join(name);
    let not_ours = || {
        format!(
            "Halterio didn’t install “{name}”, so it leaves it alone. Open its folder to change it."
        )
    };
    match std::fs::symlink_metadata(&dir) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Err(not_ours()),
        Err(_) => return Err(format!("There’s no skill “{name}” installed any more.")),
    }
    let managed = read_marker(&dir).ok_or_else(not_ours)?;
    Ok((dir, managed))
}

/// Whether `root` holds a folder named `name`, in any letter case (macOS
/// and Windows folders ignore it).
fn taken(root: &Path, name: &str) -> Option<String> {
    if std::fs::symlink_metadata(root.join(name)).is_ok() {
        return Some(name.to_owned());
    }
    std::fs::read_dir(root)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .find(|existing| existing.eq_ignore_ascii_case(name))
}

/// Every skill the agents see outside a project, with the agents that see
/// each.
pub async fn list(home: &Path) -> Result<SkillsSnapshot, String> {
    let home = home.to_path_buf();
    tokio::task::spawn_blocking(move || list_blocking(&home))
        .await
        .map_err(|error| error.to_string())
}

fn list_blocking(home: &Path) -> SkillsSnapshot {
    let root = install_root(home);
    let canonical_root = std::fs::canonicalize(&root).ok();
    let mut skills: Vec<(PathBuf, GlobalSkill)> = Vec::new();
    for agent in AGENTS {
        let found = match halterio_harness::discover_global(agent, home) {
            Ok(found) => found,
            Err(error) => {
                tracing::warn!(%error, ?agent, "skills manager: discovery failed");
                continue;
            }
        };
        for skill in found {
            let file = PathBuf::from(&skill.path);
            let key = std::fs::canonicalize(&file).unwrap_or_else(|_| file.clone());
            if let Some((_, known)) = skills.iter_mut().find(|(known, _)| *known == key) {
                if !known.agents.contains(&agent) {
                    known.agents.push(agent);
                }
                continue;
            }
            let dir = if file.file_name().is_some_and(|name| name == "SKILL.md") {
                file.parent().map(Path::to_path_buf).unwrap_or_else(|| file.clone())
            } else {
                file.clone()
            };
            let in_root = dir.parent().is_some_and(|parent| {
                parent == root
                    || canonical_root
                        .as_deref()
                        .is_some_and(|canonical| std::fs::canonicalize(parent).ok().as_deref() == Some(canonical))
            });
            let managed = in_root
                .then(|| read_marker(&dir))
                .flatten()
                // The folder's own name, not the front matter's, is what
                // update and remove address.
                .filter(|_| dir.file_name().and_then(|n| n.to_str()).is_some_and(|n| check_name(n).is_ok()));
            skills.push((
                key,
                GlobalSkill {
                    name: skill.name,
                    description: skill.description,
                    dir: dir.to_string_lossy().into_owned(),
                    file: skill.path,
                    agents: vec![agent],
                    managed,
                },
            ));
        }
    }
    let mut skills: Vec<GlobalSkill> = skills.into_iter().map(|(_, skill)| skill).collect();
    skills.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.dir.cmp(&b.dir))
    });
    SkillsSnapshot {
        install_root: root.to_string_lossy().into_owned(),
        skills,
    }
}

/// Fetch `source` and answer its `SKILL.md`; nothing is installed.
pub async fn preview(home: &Path, source: &SkillSource) -> Result<SkillPreview, String> {
    let fetched = fetch(home, source).await?;
    let home = home.to_path_buf();
    let source = source.clone();
    tokio::task::spawn_blocking(move || {
        let tree = scan(&fetched.dir)?;
        let skill = read_skill(&fetched.dir, &tree)?;
        let bytes = std::fs::read(fetched.dir.join("SKILL.md"))
            .map_err(|error| io_failure("read SKILL.md", error))?;
        let truncated = bytes.len() > PREVIEW_BYTES;
        let mut end = bytes.len().min(PREVIEW_BYTES);
        while end > 0 && std::str::from_utf8(&bytes[..end]).is_err() {
            end -= 1;
        }
        let text = String::from_utf8_lossy(&bytes[..end]).into_owned();
        let root = install_root(&home);
        let status = match taken(&root, &skill.name) {
            None => PreviewStatus::New,
            Some(existing) => match managed_dir(&root, &existing) {
                Ok((_, managed))
                    if existing == skill.name
                        && managed.commit.is_some()
                        && managed.commit == fetched.commit
                        && managed.source == source =>
                {
                    PreviewStatus::UpToDate
                }
                Ok((_, managed)) if existing == skill.name && managed.source == source => {
                    PreviewStatus::Update
                }
                Ok(_) if existing == skill.name => PreviewStatus::OtherSource,
                _ => PreviewStatus::Taken,
            },
        };
        Ok(SkillPreview {
            name: skill.name,
            description: skill.description,
            text,
            truncated,
            files: tree.files.len(),
            bytes: tree.bytes,
            scripts: tree.scripts(),
            skipped: tree.skipped,
            commit: fetched.commit.clone(),
            status,
        })
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Install `source` into `~/.agents/skills/<name>`. A name that is taken
/// is an error, even when this page installed it: that is [`update`].
pub async fn install(
    home: &Path,
    source: &SkillSource,
    expected_commit: Option<&str>,
) -> Result<SkillsSnapshot, String> {
    let _changes = CHANGES.lock().await;
    let fetched = fetch(home, source).await?;
    check_commit(&fetched, expected_commit)?;
    let home_owned = home.to_path_buf();
    let source = source.clone();
    tokio::task::spawn_blocking(move || {
        let root = install_root(&home_owned);
        let tree = scan(&fetched.dir)?;
        let skill = read_skill(&fetched.dir, &tree)?;
        if let Some(existing) = taken(&root, &skill.name) {
            return Err(match managed_dir(&root, &existing) {
                Ok(_) if existing == skill.name => format!(
                    "“{}” is installed already. Use Update on its row to fetch it again.",
                    skill.name
                ),
                _ => format!(
                    "There’s a skill in {} already. Remove or rename that folder first.",
                    root.join(&existing).display()
                ),
            });
        }
        let staged = stage(&root, &fetched, &tree, &source)?;
        std::fs::rename(staged.path(), root.join(&skill.name)).map_err(|error| {
            io_failure("move the skill into place", error)
        })?;
        Ok(())
    })
    .await
    .map_err(|error| error.to_string())??;
    list(home).await
}

/// Fetch a skill this page installed from where it came from, and replace
/// it. The fetched skill must keep its name. `previewed` is the source the
/// person looked at: an update from any other is refused, so what is
/// installed is always what was read.
pub async fn update(
    home: &Path,
    name: &str,
    previewed: Option<&SkillSource>,
    expected_commit: Option<&str>,
) -> Result<SkillsSnapshot, String> {
    let _changes = CHANGES.lock().await;
    let root = install_root(home);
    let (dir, managed) = managed_dir(&root, name)?;
    if previewed.is_some_and(|previewed| *previewed != managed.source) {
        return Err(format!(
            "“{name}” was installed from {}. Remove it first to install this one.",
            managed.source.label()
        ));
    }
    let fetched = fetch(home, &managed.source).await?;
    check_commit(&fetched, expected_commit)?;
    let name = name.to_owned();
    tokio::task::spawn_blocking(move || {
        let tree = scan(&fetched.dir)?;
        let skill = read_skill(&fetched.dir, &tree)?;
        if skill.name != name {
            return Err(format!(
                "The skill there is called “{}” now, not “{name}”. Remove this one and install that \
                 one instead.",
                skill.name
            ));
        }
        let staged = stage(&root, &fetched, &tree, &managed.source)?;
        // Swap: the old folder steps aside into the staging folder, the new
        // one takes its place, and the old one goes. A failed swap puts the
        // old one back.
        let parked = staged
            .path()
            .parent()
            .ok_or_else(|| "Halterio couldn’t stage the update.".to_string())?
            .join(format!("old-{}", uuid::Uuid::new_v4()));
        std::fs::rename(&dir, &parked).map_err(|error| io_failure("replace the skill", error))?;
        if let Err(error) = std::fs::rename(staged.path(), &dir) {
            let _ = std::fs::rename(&parked, &dir);
            return Err(io_failure("replace the skill", error));
        }
        if let Err(error) = std::fs::remove_dir_all(&parked) {
            tracing::warn!(%error, path = %parked.display(), "skills manager: old copy left behind");
        }
        Ok(())
    })
    .await
    .map_err(|error| error.to_string())??;
    list(home).await
}

/// Remove a skill this page installed.
pub async fn remove(home: &Path, name: &str) -> Result<SkillsSnapshot, String> {
    let _changes = CHANGES.lock().await;
    let root = install_root(home);
    let name = name.to_owned();
    tokio::task::spawn_blocking(move || {
        let (dir, _) = managed_dir(&root, &name)?;
        // `remove_dir_all` removes a symlink inside, never what it points at.
        std::fs::remove_dir_all(&dir).map_err(|error| io_failure("remove the skill", error))
    })
    .await
    .map_err(|error| error.to_string())??;
    list(home).await
}

fn check_commit(fetched: &Fetched, expected: Option<&str>) -> Result<(), String> {
    match (expected, fetched.commit.as_deref()) {
        // A commit was previewed and something else (or no commit, a
        // folder) was fetched.
        (Some(expected), commit) if commit != Some(expected) => Err(
            "The repository changed since you looked at it. Look at the skill again before \
             installing it."
                .into(),
        ),
        _ => Ok(()),
    }
}

/// Copy the skill's files and its marker into a fresh staging folder next
/// to `root`. Dropping the result removes it, so a failed install leaves
/// nothing behind.
fn stage(
    root: &Path,
    fetched: &Fetched,
    tree: &Tree,
    source: &SkillSource,
) -> Result<tempfile::TempDir, String> {
    std::fs::create_dir_all(root).map_err(|error| io_failure("make the skills folder", error))?;
    let real_root = std::fs::canonicalize(root).map_err(|error| io_failure("read the skills folder", error))?;
    let staging_parent = real_root
        .parent()
        .ok_or_else(|| "Halterio couldn’t stage the skill.".to_string())?
        .join(STAGING_DIR);
    std::fs::create_dir_all(&staging_parent).map_err(|error| io_failure("stage the skill", error))?;
    let staged = tempfile::Builder::new()
        .prefix("skill-")
        .tempdir_in(&staging_parent)
        .map_err(|error| io_failure("stage the skill", error))?;
    for entry in &tree.files {
        let from = fetched.dir.join(&entry.relative);
        let to = staged.path().join(&entry.relative);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|error| io_failure("copy the skill", error))?;
        }
        // Re-check at copy time: the source may have changed since the scan.
        match std::fs::symlink_metadata(&from) {
            Ok(metadata) if metadata.is_file() => {}
            _ => return Err("The skill’s files changed while it was copied. Try again.".into()),
        }
        copy_file(&from, &to, entry.executable)?;
    }
    let marker = ManagedSkill {
        source: source.clone(),
        installed_at: Utc::now(),
        commit: fetched.commit.clone(),
    };
    let json = serde_json::to_vec_pretty(&marker).map_err(|error| error.to_string())?;
    std::fs::write(staged.path().join(MARKER), json)
        .map_err(|error| io_failure("write the skill’s marker", error))?;
    Ok(staged)
}

/// Copy one file's bytes into a new file: plain permissions, the execute
/// bits kept only as `0o755` (never setuid or group-writable).
fn copy_file(from: &Path, to: &Path, executable: bool) -> Result<(), String> {
    use std::io::Read;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // A file swapped for a pipe after the scan must not block the copy.
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let file = options
        .open(from)
        .map_err(|error| io_failure("copy the skill", error))?;
    if !file
        .metadata()
        .map_err(|error| io_failure("copy the skill", error))?
        .is_file()
    {
        return Err("The skill’s files changed while it was copied. Try again.".into());
    }
    let mut out = std::fs::OpenOptions::new();
    out.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        out.mode(if executable { 0o755 } else { 0o644 });
    }
    let _ = executable;
    let mut out = out.open(to).map_err(|error| io_failure("copy the skill", error))?;
    // Bounded even if the file grew since the scan.
    std::io::copy(&mut file.take(MAX_BYTES + 1), &mut out)
        .map_err(|error| io_failure("copy the skill", error))?;
    Ok(())
}

#[cfg(test)]
#[path = "skills_manager/tests.rs"]
mod tests;
