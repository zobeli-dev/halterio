//! Google's Antigravity CLI as the Antigravity runtime: `agy acp`.
//!
//! Google moved ACP into the CLI with 1.5.0. From 1.5.1 the CLI offers every
//! model on the account to every ACP client; the standalone `agy_acp_server`
//! offered models other than Gemini only to a list of editors Halterio is
//! not on, and its releases stopped (the ACP registry's last is 1.5.2, of
//! 2026-11-21). The server stays launchable only for installs that predate
//! this module; an update replaces it with the CLI.
//!
//! A launch resolves, in order: an explicit override (`ANTIGRAVITY_CLI`, or
//! the older `ANTIGRAVITY_ACP_EXECUTABLE`), the user's own CLI (`agy` on PATH
//! or in Google's install folder), Halterio's managed CLI, then a legacy
//! server. The Antigravity IDE installs a launcher script named `agy` too;
//! only a native binary that reports a CLI release counts.
//!
//! Managed installs follow Google's release manifest ([`manifest_url`]). A
//! release whose digest this build pins installs everywhere; a newer one
//! only where Google's code signature can be verified (macOS, Windows), the
//! rule the server's installs followed.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::HarnessError;
use crate::archive_install::ArchivePin;
use crate::process::{Command, Stdio};

/// the managed install's folder under `~/.halterio/adapters`.
pub(super) const ARCHIVE_NAME: &str = "antigravity-cli";
/// install marker for a release proven by Google's code signature, which has
/// no digest in Halterio's source to record instead.
pub(super) const SIGNED_MARKER: &str = "google-code-signature";
/// Google's release manifests, one per platform (`<base>/<target>.json`):
/// the source of releases newer than the pin compiled into this build.
const MANIFEST_BASE: &str =
    "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests";
/// the first CLI whose `agy acp` offers every model to every client.
pub const MIN_VERSION: semver::Version = semver::Version::new(1, 5, 1);
/// The CLI otherwise checks for updates and replaces itself, which would
/// swap the managed binary for one nothing verified. Google's docs spell the
/// value `true`.
pub const DISABLE_AUTO_UPDATE: (&str, &str) = ("AGY_CLI_DISABLE_AUTO_UPDATE", "true");

/// which Google program serves Antigravity's ACP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AntigravityRuntime {
    /// the Antigravity CLI, launched as `agy acp`.
    Cli,
    /// the standalone `agy_acp_server` that preceded it.
    LegacyServer,
}

impl AntigravityRuntime {
    /// the runtime a program is, from its file name: Google ships the server
    /// only as `agy_acp_server(.par|.exe)`.
    pub fn of(program: &Path) -> Self {
        let name = program
            .file_name()
            .map(|name| name.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if name.starts_with("agy_acp_server") {
            Self::LegacyServer
        } else {
            Self::Cli
        }
    }

    /// the folder under `GEMINI_HOME` holding this runtime's settings,
    /// conversations and (file-stored) sign-in.
    pub fn data_dir(self) -> &'static str {
        match self {
            Self::Cli => "antigravity-cli",
            Self::LegacyServer => "antigravity-acp",
        }
    }

    /// arguments that start ACP on stdio. The CLI ignores `GEMINI_HOME`, so
    /// the resolved home goes on its command line; the server reads the
    /// variable. The registry launches Linux servers with an empty `--uid`,
    /// which keeps a root-started server running as the invoking user.
    pub(super) fn launch_args(self, gemini_home: Option<&Path>) -> Vec<String> {
        match self {
            Self::Cli => {
                let mut args = vec!["acp".to_owned()];
                if let Some(home) = gemini_home {
                    args.push("--gemini-dir".to_owned());
                    args.push(home.to_string_lossy().into_owned());
                }
                args
            }
            Self::LegacyServer if cfg!(target_os = "linux") => vec!["--uid=".to_owned()],
            Self::LegacyServer => Vec::new(),
        }
    }
}

/// the CLI's file name inside a managed install.
pub(super) fn entry() -> &'static str {
    if cfg!(windows) {
        "agy.exe"
    } else {
        "antigravity"
    }
}

/// Google's name for this platform in the manifest url, and the folder and
/// file its release urls end with.
fn target() -> Option<(&'static str, &'static str, &'static str)> {
    Some(if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        ("darwin_arm64", "darwin-arm", "cli_mac_arm64.tar.gz")
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        ("darwin_amd64", "darwin-x64", "cli_mac_x64.tar.gz")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        ("linux_amd64", "linux-x64", "cli_linux_x64.tar.gz")
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        ("linux_arm64", "linux-arm", "cli_linux_arm64.tar.gz")
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        ("windows_amd64", "windows-x64", "cli_windows_x64.exe")
    } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        ("windows_arm64", "windows-arm", "cli_windows_arm64.exe")
    } else {
        return None;
    })
}

/// this platform's release manifest, `None` where Google ships no CLI.
pub fn manifest_url() -> Option<String> {
    target().map(|(name, _, _)| format!("{MANIFEST_BASE}/{name}.json"))
}

/// Google's CLI build as its manifest listed it when this build was cut;
/// `None` on platforms without one, where only an override can launch.
pub(super) fn pin() -> Option<ArchivePin> {
    let (url, sha512) = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        (
            "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.5.27-6126849739325440/darwin-arm/cli_mac_arm64.tar.gz",
            "3a6b3b50c27d2977439518818bfedb18f76df7248be7b0a9fe8cfdc2fd70e1fdd761be1fff08ef58311f9b90484ae80cf169d00a4925ecbdd8307875423b1ff2",
        )
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        (
            "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.5.27-6126849739325440/darwin-x64/cli_mac_x64.tar.gz",
            "bb9490c4279769d4e5a0c9e8719ef16e77a40815bc42f5ea5a7f67c6b93148d39c8e8ced5faacdd225532967f7b42bf6363dd525b9974a443bd0d30f5e75289a",
        )
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        (
            "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.5.27-6126849739325440/linux-x64/cli_linux_x64.tar.gz",
            "10e4b681c388e020d56f25e07c1838d5dee2a23a57b2cd36bc354c02a58d212b6cbc3b0b7e713c8acd697ac1e74317abbd60aeebb6351ae21c3a158c7ecef8be",
        )
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        (
            "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.5.27-6126849739325440/linux-arm/cli_linux_arm64.tar.gz",
            "a3fd0c0844122e9c49471dca97064a34767291243466465be87ade0a258c2f3f36b206b3d0b3c4d281464a8541f56f8675c179952bb258b75d018b95e4d2bf23",
        )
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        (
            "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.5.27-6126849739325440/windows-x64/cli_windows_x64.exe",
            "de9b1eb9e7d32996152a3432ad3a6eadce4ca29ee60356e002a6d16849ffc15976bc8b3455d2289b2b661ec31c35e7ad7efb8cd58ecd495df73499493cdd0b39",
        )
    } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        (
            "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.5.27-6126849739325440/windows-arm/cli_windows_arm64.exe",
            "e0b2ab6f9dfaf4fbdf114d0a8eec1ec22789d9f7f275b752da92864b14d450987e6b7f5267474b8548e8e89f6dcd415412665ff96f396e78c79ab4e8fc70ee79",
        )
    } else {
        return None;
    };
    Some(ArchivePin {
        name: ARCHIVE_NAME,
        version: "1.5.27",
        url,
        entry: entry(),
        sha512,
    })
}

/// a CLI release a manifest named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntigravityRelease {
    pub version: String,
    /// url and SHA-512, `None` when the manifest's url is not Google's
    /// release of this version for this platform.
    archive: Option<(String, String)>,
}

impl AntigravityRelease {
    /// whether Halterio can prove this release's origin before installing it.
    pub fn installable(&self) -> bool {
        pin().is_some_and(|pin| pin.version == self.version)
            || (crate::code_signature::SUPPORTED && self.archive.is_some())
    }
}

/// the release a manifest (`{version, url, sha512}`) names.
pub fn release_from_manifest(manifest: &Value) -> Option<AntigravityRelease> {
    let version = manifest.get("version")?.as_str()?;
    semver::Version::parse(version).ok()?;
    let archive = manifest
        .get("url")
        .and_then(Value::as_str)
        .filter(|url| is_release_url(url, version))
        .zip(
            manifest
                .get("sha512")
                .and_then(Value::as_str)
                .filter(|digest| {
                    digest.len() == 128 && digest.chars().all(|c| c.is_ascii_hexdigit())
                }),
        )
        .map(|(url, digest)| (url.to_owned(), digest.to_ascii_lowercase()));
    Some(AntigravityRelease {
        version: version.to_owned(),
        archive,
    })
}

/// `https://storage.googleapis.com/antigravity-public/antigravity-cli/<version>-<build>/<folder>/<file>`
/// for this platform and nothing else.
fn is_release_url(url: &str, version: &str) -> bool {
    let Some((_, folder, file)) = target() else {
        return false;
    };
    let Ok(url) = reqwest::Url::parse(url) else {
        return false;
    };
    if url.scheme() != "https"
        || url.host_str() != Some("storage.googleapis.com")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return false;
    }
    let Some(rest) = url
        .path()
        .strip_prefix("/antigravity-public/antigravity-cli/")
        .and_then(|rest| rest.strip_prefix(version))
        .and_then(|rest| rest.strip_prefix('-'))
    else {
        return false;
    };
    let Some((build, tail)) = rest.split_once('/') else {
        return false;
    };
    !build.is_empty()
        && build.chars().all(|c| c.is_ascii_digit())
        && tail == format!("{folder}/{file}")
}

/// install the pinned CLI (Settings' Install action).
pub(super) async fn install_pinned() -> Result<PathBuf, HarnessError> {
    let pin = pin().ok_or_else(|| {
        HarnessError::NotInstalled("Google ships no Antigravity CLI for this platform".into())
    })?;
    crate::archive_install::ensure_installed(pin, "Antigravity").await
}

/// install `release` beside earlier ones; launches switch to it once complete.
pub async fn install_release(release: &AntigravityRelease) -> Result<PathBuf, HarnessError> {
    if let Some(pin) = pin().filter(|pin| pin.version == release.version) {
        return crate::archive_install::ensure_installed(pin, "Antigravity").await;
    }
    if !crate::code_signature::SUPPORTED {
        return Err(HarnessError::Install(format!(
            "Antigravity {} is not pinned by this build of Halterio; update Halterio to install it",
            release.version
        )));
    }
    let (url, sha512) = release.archive.as_ref().ok_or_else(|| {
        HarnessError::Install(format!(
            "Google's manifest lists no Antigravity {} download for this platform",
            release.version
        ))
    })?;
    let verified = crate::archive_install::VerifiedRelease {
        name: ARCHIVE_NAME,
        version: &release.version,
        url,
        entry: entry(),
        marker: SIGNED_MARKER,
        sha512: Some(sha512),
    };
    let expected = release.version.clone();
    crate::archive_install::install_verified(&verified, "Antigravity", |dir| async move {
        crate::code_signature::verify_google_signed(&dir).await?;
        // a signature proves Google built the CLI, not that it is the release
        // the manifest named; the install directory, and so launch order, is
        // keyed by that name.
        confirm_reported_version(&dir.join(entry()), &expected).await
    })
    .await
}

const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(60);

async fn confirm_reported_version(cli: &Path, expected: &str) -> Result<(), HarnessError> {
    let mut command = Command::new(cli);
    command
        .arg("--version")
        .env(DISABLE_AUTO_UPDATE.0, DISABLE_AUTO_UPDATE.1)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let output = tokio::time::timeout(VERSION_PROBE_TIMEOUT, command.output())
        .await
        .map_err(|_| {
            HarnessError::Install(format!(
                "the downloaded Antigravity CLI did not report its version within {}s",
                VERSION_PROBE_TIMEOUT.as_secs()
            ))
        })??;
    match cli_version(&String::from_utf8_lossy(&output.stdout)) {
        Some(reported) if reported.to_string() == expected => Ok(()),
        Some(reported) => Err(HarnessError::Install(format!(
            "Google's manifest lists Antigravity {expected}, but its download is {reported}"
        ))),
        None => Err(HarnessError::Install(format!(
            "the downloaded Antigravity {expected} CLI reported no version"
        ))),
    }
}

/// the release `agy --version` prints: the version alone on one line. The
/// IDE's `agy` launcher prints its own version, a commit and an arch.
pub fn cli_version(output: &str) -> Option<semver::Version> {
    let mut lines = output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    let version = lines.next()?;
    if lines.next().is_some() {
        return None;
    }
    semver::Version::parse(version.trim_start_matches('v')).ok()
}

/// completed managed installs whose marker proves their origin: a digest
/// this build pins, or Google's verified code signature.
pub(super) fn trusted_installs() -> Vec<(semver::Version, PathBuf)> {
    let pin = pin();
    crate::archive_install::installed_versions(ARCHIVE_NAME)
        .into_iter()
        .filter_map(|(version, marker)| {
            let parsed = semver::Version::parse(&version).ok()?;
            let trusted = pin
                .as_ref()
                .is_some_and(|pin| pin.version == version && pin.sha512 == marker)
                || (crate::code_signature::SUPPORTED && marker == SIGNED_MARKER);
            if !trusted || parsed < MIN_VERSION {
                return None;
            }
            crate::archive_install::installed_entry_with_marker(
                ARCHIVE_NAME,
                &version,
                entry(),
                &marker,
            )
            .map(|entry| (parsed, entry))
        })
        .collect()
}

pub(super) fn newest_install() -> Option<(semver::Version, PathBuf)> {
    trusted_installs()
        .into_iter()
        .max_by(|(left, _), (right, _)| left.cmp(right))
}

/// where Google's installer puts the CLI besides PATH.
fn install_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if cfg!(windows) {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            paths.push(PathBuf::from(local).join("agy").join("bin").join("agy.exe"));
        }
    } else if let Some(home) = crate::executable::home_dir() {
        paths.push(home.join(".local").join("bin").join("agy"));
    }
    paths
}

/// the newest compatible CLI the user installed themselves.
pub(super) fn find_user_cli() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    crate::executable::find_on_paths_matching_with(
        "agy",
        install_paths(),
        &|key| std::env::var_os(key),
        crate::shell_env::user_path(),
        crate::executable::Platform::current(),
        |path| {
            if is_native_binary(path)
                && !candidates
                    .iter()
                    .any(|known: &PathBuf| same_file(known, path))
            {
                candidates.push(path.to_path_buf());
            }
            false
        },
    );
    candidates
        .into_iter()
        .filter_map(|path| {
            let version = crate::executable::binary_version(&path)?;
            (version >= MIN_VERSION).then_some((version, path))
        })
        .max_by(|(left, _), (right, _)| left.cmp(right))
        .map(|(_, path)| path)
}

fn same_file(left: &Path, right: &Path) -> bool {
    match (left.canonicalize(), right.canonicalize()) {
        (Ok(left), Ok(right)) => left == right,
        _ => left == right,
    }
}

/// a Mach-O, ELF or PE image: the CLI is one, the IDE's `agy` is a script
/// (`agy.cmd` on Windows).
fn is_native_binary(path: &Path) -> bool {
    use std::io::Read;
    if cfg!(windows)
        && !path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
    {
        return false;
    }
    let mut magic = [0_u8; 4];
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    if file.read_exact(&mut magic).is_err() {
        return false;
    }
    matches!(
        magic,
        [0x7f, b'E', b'L', b'F']
            | [0xcf, 0xfa, 0xed, 0xfe]
            | [0xfe, 0xed, 0xfa, 0xcf]
            | [0xca, 0xfe, 0xba, 0xbe]
    ) || magic[..2] == *b"MZ"
}

/// how long a sign-in check is trusted. A definite answer outlives an
/// inconclusive one, which is retried soon.
const STATUS_TTL: Duration = Duration::from_secs(60);
const INCONCLUSIVE_STATUS_TTL: Duration = Duration::from_secs(10);
const STATUS_TIMEOUT: Duration = Duration::from_secs(30);

type StatusCache = Mutex<Option<(PathBuf, Instant, Option<bool>)>>;

static SIGN_IN_STATUS: StatusCache = Mutex::new(None);

/// Whether the CLI at `cli` holds a usable sign-in. The CLI keeps it in the
/// OS keyring (or its own file store) under names it does not document, so
/// the CLI answers: `agy models` lists the account's models, or says "Please
/// sign in". `None` when it answered neither way (offline, timed out).
pub async fn signed_in(cli: &Path) -> Option<bool> {
    {
        let cache = SIGN_IN_STATUS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((path, at, status)) = cache.as_ref()
            && path == cli
        {
            let ttl = if status.is_some() {
                STATUS_TTL
            } else {
                INCONCLUSIVE_STATUS_TTL
            };
            if at.elapsed() < ttl {
                return *status;
            }
        }
    }
    let status = probe_sign_in(cli).await;
    *SIGN_IN_STATUS.lock().unwrap_or_else(|e| e.into_inner()) =
        Some((cli.to_path_buf(), Instant::now(), status));
    status
}

/// drop the cached sign-in check, after a sign-in or sign-out.
pub fn forget_sign_in_status() {
    *SIGN_IN_STATUS.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

async fn probe_sign_in(cli: &Path) -> Option<bool> {
    let mut command = Command::new(cli);
    command
        .arg("models")
        .env(DISABLE_AUTO_UPDATE.0, DISABLE_AUTO_UPDATE.1)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    crate::compose_child_path(&mut command, cli);
    if let Some(home) = crate::executable::home_dir() {
        command.current_dir(home);
    }
    let output = tokio::time::timeout(STATUS_TIMEOUT, command.output())
        .await
        .ok()?
        .ok()?;
    sign_in_status(
        output.status.success(),
        &format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ),
    )
}

fn sign_in_status(success: bool, output: &str) -> Option<bool> {
    if output.contains("Please sign in") {
        Some(false)
    } else if success {
        Some(true)
    } else {
        None
    }
}

/// The CLI opens its sign-in page with the platform's opener (`open`,
/// `xdg-open`) from PATH and ignores `$BROWSER`. A shim of that name, first
/// on the sign-in's PATH, records the url instead, so Halterio can show it
/// (and forward it to the device that asked). Windows keeps the CLI's own
/// browser launch.
pub(super) struct UrlCapture {
    dir: crate::scratch::ScratchDir,
}

/// the variable naming the file the shim appends urls to.
const URL_FILE_ENV: &str = "HALTERIO_AGY_SIGN_IN_URLS";
const URL_FILE: &str = "urls";

impl UrlCapture {
    #[cfg(unix)]
    pub(super) fn new() -> std::io::Result<Self> {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::scratch::ScratchDir::new("agy-sign-in")?;
        let script = "#!/bin/sh\n\
            [ -n \"$HALTERIO_AGY_SIGN_IN_URLS\" ] && printf '%s\\n' \"$1\" >> \"$HALTERIO_AGY_SIGN_IN_URLS\"\n\
            exit 0\n";
        for name in ["open", "xdg-open", "x-www-browser", "www-browser"] {
            let shim = dir.path().join(name);
            std::fs::write(&shim, script)?;
            std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(Self { dir })
    }

    #[cfg(not(unix))]
    pub(super) fn new() -> std::io::Result<Self> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "the Antigravity CLI opens its own browser on Windows",
        ))
    }

    /// put the shims ahead of every other directory on `command`'s PATH.
    /// Call after the PATH is composed.
    pub(super) fn apply(&self, command: &mut Command) {
        let std = command.as_std_mut();
        let current = std
            .get_envs()
            .find(|(key, _)| *key == "PATH")
            .and_then(|(_, value)| value.map(ToOwned::to_owned))
            .or_else(|| std::env::var_os("PATH"))
            .unwrap_or_default();
        let mut dirs = vec![self.dir.path().to_path_buf()];
        dirs.extend(std::env::split_paths(&current));
        if let Ok(path) = std::env::join_paths(dirs) {
            std.env("PATH", path);
        }
        std.env(URL_FILE_ENV, self.dir.path().join(URL_FILE));
    }

    /// every url the CLI tried to open so far.
    pub(super) fn urls(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.path().join(URL_FILE))
            .map(|text| {
                text.lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_is_named_by_the_program() {
        assert_eq!(
            AntigravityRuntime::of(Path::new("/x/agy_acp_server.par")),
            AntigravityRuntime::LegacyServer
        );
        #[cfg(windows)]
        assert_eq!(
            AntigravityRuntime::of(Path::new("C:\\x\\AGY_ACP_SERVER.EXE")),
            AntigravityRuntime::LegacyServer
        );
        assert_eq!(
            AntigravityRuntime::of(Path::new("/x/agy")),
            AntigravityRuntime::Cli
        );
        assert_eq!(
            AntigravityRuntime::of(Path::new("/x/antigravity")),
            AntigravityRuntime::Cli
        );
    }

    #[test]
    fn cli_launch_names_the_gemini_home_because_the_cli_ignores_the_variable() {
        assert_eq!(
            AntigravityRuntime::Cli.launch_args(Some(Path::new("/home/u/.gemini"))),
            ["acp", "--gemini-dir", "/home/u/.gemini"]
        );
        assert_eq!(AntigravityRuntime::Cli.launch_args(None), ["acp"]);
        let legacy = AntigravityRuntime::LegacyServer.launch_args(Some(Path::new("/g")));
        assert_eq!(legacy.is_empty(), !cfg!(target_os = "linux"));
    }

    #[test]
    fn cli_version_accepts_only_the_clis_one_line_answer() {
        assert_eq!(
            cli_version("1.5.27\n"),
            Some(semver::Version::new(1, 5, 27))
        );
        // the IDE's launcher: version, commit, arch
        assert_eq!(
            cli_version("1.107.0\n62335c71d47037adf0a8de54e250bb8ea6016b15\narm64\n"),
            None
        );
        assert_eq!(cli_version("Antigravity CLI"), None);
        assert_eq!(cli_version(""), None);
    }

    fn manifest(url: &str) -> Value {
        serde_json::json!({
            "version": "1.6.0",
            "url": url,
            "sha512": "AB".repeat(64),
        })
    }

    #[test]
    fn manifest_releases_accept_only_googles_download_for_this_platform() {
        let Some((_, folder, file)) = target() else {
            return;
        };
        let good = format!(
            "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.6.0-123/{folder}/{file}"
        );
        let release = release_from_manifest(&manifest(&good)).unwrap();
        assert_eq!(release.version, "1.6.0");
        assert_eq!(release.archive, Some((good.clone(), "ab".repeat(64))));
        assert_eq!(release.installable(), crate::code_signature::SUPPORTED);

        for bad in [
            good.replace("https://", "http://"),
            good.replace("storage.googleapis.com", "storage.googleapis.com.evil.test"),
            good.replace("1.6.0-123", "1.5.0-123"),
            good.replace("1.6.0-123", "1.6.0-12a"),
            good.replace(file, "cli_other.tar.gz"),
            format!("{good}?x=1"),
        ] {
            let release = release_from_manifest(&manifest(&bad)).unwrap();
            assert_eq!(release.archive, None, "{bad}");
            assert!(!release.installable() || pin().is_some_and(|p| p.version == "1.6.0"));
        }
        let mut short = manifest(&good);
        short["sha512"] = "ab".into();
        assert_eq!(release_from_manifest(&short).unwrap().archive, None);
        assert!(release_from_manifest(&serde_json::json!({"version": "nope"})).is_none());
    }

    #[test]
    fn the_pinned_release_is_googles_and_installable() {
        let Some(pin) = pin() else {
            return;
        };
        assert!(is_release_url(pin.url, pin.version), "{}", pin.url);
        assert_eq!(pin.sha512.len(), 128);
        let release = AntigravityRelease {
            version: pin.version.to_owned(),
            archive: None,
        };
        assert!(release.installable());
        assert!(semver::Version::parse(pin.version).unwrap() >= MIN_VERSION);
    }

    #[test]
    fn sign_in_status_reads_the_clis_answer() {
        assert_eq!(
            sign_in_status(
                false,
                "Fetching available models...\nError: Please sign in to view available models."
            ),
            Some(false)
        );
        assert_eq!(sign_in_status(true, "gemini-3.1-pro\n"), Some(true));
        assert_eq!(sign_in_status(false, "Error: network unreachable"), None);
    }

    #[test]
    fn only_native_images_count_as_the_cli() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir
            .path()
            .join(if cfg!(windows) { "agy.exe" } else { "agy" });
        std::fs::write(&script, "#!/usr/bin/env bash\nexec antigravity \"$@\"\n").unwrap();
        assert!(!is_native_binary(&script));
        let elf = dir
            .path()
            .join(if cfg!(windows) { "elf.exe" } else { "elf" });
        std::fs::write(&elf, b"\x7fELF\x02\x01\x01").unwrap();
        assert!(is_native_binary(&elf));
        let pe = dir.path().join(if cfg!(windows) { "pe.exe" } else { "pe" });
        std::fs::write(&pe, b"MZ\x90\x00").unwrap();
        assert!(is_native_binary(&pe));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn signed_release_must_report_the_manifest_version() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let cli = dir.path().join("antigravity");
        std::fs::write(&cli, "#!/bin/sh\necho 1.6.0\n").unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        confirm_reported_version(&cli, "1.6.0").await.unwrap();
        let error = confirm_reported_version(&cli, "9.9.9").await.unwrap_err();
        assert!(error.to_string().contains("download is 1.6.0"), "{error}");

        std::fs::write(&cli, "#!/bin/sh\necho 1.107.0; echo 62335c71; echo arm64\n").unwrap();
        let error = confirm_reported_version(&cli, "1.107.0").await.unwrap_err();
        assert!(error.to_string().contains("reported no version"), "{error}");
    }

    /// downloads Google's real CLI (~90 MB). run with
    /// `HALTERIO_TEST_AGY_LIVE_SIGNED=1 HALTERIO_ADAPTERS_DIR=<empty dir>`.
    #[tokio::test]
    async fn live_release_is_refused_when_it_misreports_its_version() {
        if std::env::var_os("HALTERIO_TEST_AGY_LIVE_SIGNED").is_none() {
            return;
        }
        let pin = pin().unwrap();
        // Google's signed CLI, listed under a version it is not
        let release = AntigravityRelease {
            version: "9.9.9".into(),
            archive: Some((pin.url.to_owned(), pin.sha512.to_owned())),
        };
        assert!(release.installable());
        let error = install_release(&release).await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains(&format!("download is {}", pin.version)),
            "{error}"
        );
        assert!(trusted_installs().is_empty());
        let adapters = crate::adapter_install::adapters_root().unwrap();
        assert!(!adapters.join(ARCHIVE_NAME).join("9.9.9").exists());

        // the pinned release itself installs and launches
        let entry = install_pinned().await.unwrap();
        assert_eq!(newest_install().map(|(_, entry)| entry), Some(entry));
    }

    #[cfg(unix)]
    #[test]
    fn url_capture_records_what_the_cli_tries_to_open() {
        let capture = UrlCapture::new().unwrap();
        let mut command = Command::new("sh");
        command.args([
            "-c",
            "open 'https://accounts.google.com/o/oauth2/auth?a=1&b=2'",
        ]);
        command.as_std_mut().env("PATH", "/usr/bin:/bin");
        capture.apply(&mut command);
        let status = command.as_std_mut().status().unwrap();
        assert!(status.success());
        assert_eq!(
            capture.urls(),
            ["https://accounts.google.com/o/oauth2/auth?a=1&b=2"]
        );
    }
}
