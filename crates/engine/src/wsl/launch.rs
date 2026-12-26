//! Running things inside a distro with `wsl.exe -d <distro> --exec …`, and
//! where the distro's engine lives (design §2.3–2.4).
//!
//! `--exec` runs the program without a shell, so arguments reach it as given;
//! the one shell script here takes its values as positional parameters, never
//! spliced into its text.

/// Printed before the probe's answers, so anything a distro prints first
/// (a warning from wsl.exe, say) can't be mistaken for them.
const PROBE_MARKER: &str = "halterio-wsl-probe";

/// `sh -c` script for [`probe_args`]: the marker, then `$HOME`, `uname -m`,
/// the glibc version (empty on musl), where WSL mounts `C:` (`/mnt/c/` unless
/// `wsl.conf` moves it) and `$PATH`, one per line.
const PROBE_SCRIPT: &str = r#"printf '%s\n%s\n%s\n%s\n%s\n%s\n' "$1" "$HOME" "$(uname -m)" "$(getconf GNU_LIBC_VERSION 2>/dev/null)" "$(wslpath -u 'C:\' 2>/dev/null)" "$PATH""#;

/// Printed by [`VERSION_SCRIPT`] when there's no engine at the path yet.
const MISSING_MARKER: &str = "halterio-engine-missing";

/// `sh -c` script for [`version_args`]: an absent engine is reported, not an
/// error, so one that's there but won't start (a glibc too old for it) can
/// be told apart from one that was never installed.
const VERSION_SCRIPT: &str = r#"[ -e "$1" ] || { echo halterio-engine-missing; exit 0; }
exec "$1" --version"#;

/// `sh -c` script that unpacks the engine from a release tarball on stdin.
/// `$1` is the destination directory, `$2` the tarball's top directory.
/// It unpacks beside the destination and renames, so an interrupted
/// install never leaves a half-written engine where one is expected.
const INSTALL_SCRIPT: &str = r#"set -eu
dest="$1"
top="$2"
parent="$(dirname "$dest")"
mkdir -p "$parent"
stage="$(mktemp -d "$parent/.install-XXXXXX")"
trap 'rm -rf "$stage"' EXIT
tar -xzf - -C "$stage" "$top/halterio-engine"
chmod 755 "$stage/$top/halterio-engine"
rm -rf "$dest"
mv "$stage/$top" "$dest"
"#;

/// What the probe learns about a distro's default user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Probe {
    pub home: String,
    /// `uname -m`: `x86_64` or `aarch64`, as the release tarballs name them.
    pub arch: String,
    /// `(major, minor)` of the distro's glibc; `None` on musl (Alpine).
    pub glibc: Option<(u32, u32)>,
    /// `$PATH` without the Windows folders WSL appends to it.
    pub linux_path: String,
}

/// Where Halterio keeps its engine and data inside a distro:
/// `~/.halterio/wsl-host`, apart from a native Linux install's `~/.halterio`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Layout {
    root: String,
}

impl Layout {
    pub fn new(home: &str) -> Self {
        Self {
            root: format!("{}/.halterio/wsl-host", home.trim_end_matches('/')),
        }
    }

    pub fn app_dir(&self, version: &str) -> String {
        format!("{}/app/{version}", self.root)
    }

    pub fn engine(&self, version: &str) -> String {
        format!("{}/halterio-engine", self.app_dir(version))
    }

    pub fn data_dir(&self) -> String {
        format!("{}/data", self.root)
    }

    pub fn ipc_token(&self) -> String {
        format!(
            "{}/{}/{}",
            self.data_dir(),
            halterio_rpc::ipc_auth::TOKEN_DIR_NAME,
            halterio_rpc::ipc_auth::TOKEN_FILE_NAME
        )
    }

    /// Where a distro engine up to 0.9.2 published its token.
    pub fn legacy_ipc_token(&self) -> String {
        format!(
            "{}/{}",
            self.data_dir(),
            halterio_rpc::ipc_auth::TOKEN_FILE_NAME
        )
    }
}

/// The engine tarball for `version` on `arch`, and its top directory: the
/// engine on its own (`scripts/package-linux-engine.sh`), built for an older
/// glibc than the full Linux app (from 0.5.1 on).
pub(crate) fn tarball(version: &str, arch: &str) -> (String, String) {
    let top = format!("halterio-{version}-linux-{arch}-engine");
    (format!("{top}.tar.gz"), top)
}

fn in_distro(distro: &str) -> Vec<String> {
    ["-d", distro, "--exec"].map(str::to_owned).to_vec()
}

pub(crate) fn probe_args(distro: &str) -> Vec<String> {
    let mut args = in_distro(distro);
    args.extend(["sh", "-c", PROBE_SCRIPT, "sh", PROBE_MARKER].map(str::to_owned));
    args
}

pub(crate) fn parse_probe(stdout: &str) -> Option<Probe> {
    let mut lines = stdout
        .lines()
        .skip_while(|line| line.trim() != PROBE_MARKER);
    lines.next()?;
    let home = lines.next()?.trim().to_owned();
    let arch = lines.next()?.trim().to_owned();
    if !home.starts_with('/') || arch.is_empty() {
        return None;
    }
    // Older answers end here; what follows is best-effort.
    let glibc = lines.next().and_then(parse_glibc);
    let windows_root = lines
        .next()
        .map(str::trim)
        .and_then(|c| c.strip_suffix("c/").or_else(|| c.strip_suffix("c")))
        .filter(|root| root.starts_with('/') && root.ends_with('/'))
        .unwrap_or("/mnt/")
        .to_owned();
    let linux_path = lines
        .next()
        .map(|path| without_windows_folders(path.trim(), &windows_root))
        .unwrap_or_default();
    Some(Probe {
        home,
        arch,
        glibc,
        linux_path,
    })
}

/// `glibc 2.35` → `(2, 35)`.
fn parse_glibc(line: &str) -> Option<(u32, u32)> {
    let version = line.trim().strip_prefix("glibc ")?;
    let mut parts = version.split('.');
    let major = parts.next()?.trim().parse().ok()?;
    let minor = parts
        .next()?
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .ok()?;
    Some((major, minor))
}

/// `$PATH` minus the Windows folders WSL appends (`/mnt/c/…` and the other
/// drive letters under `root`). Those hold Windows programs: npm's `codex`
/// shim there would pass for a Linux install of Codex, and an agent in the
/// distro must run Linux tools against Linux paths.
pub(crate) fn without_windows_folders(path: &str, root: &str) -> String {
    let windows = |dir: &str| {
        dir.strip_prefix(root).is_some_and(|rest| {
            let mut chars = rest.chars();
            chars.next().is_some_and(|c| c.is_ascii_alphabetic())
                && matches!(chars.next(), None | Some('/'))
        })
    };
    path.split(':')
        .filter(|dir| !dir.is_empty() && !windows(dir))
        .collect::<Vec<_>>()
        .join(":")
}

pub(crate) fn version_args(distro: &str, engine: &str) -> Vec<String> {
    let mut args = in_distro(distro);
    args.extend(["sh", "-c", VERSION_SCRIPT, "sh", engine].map(str::to_owned));
    args
}

/// What [`version_args`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Installed<'a> {
    Missing,
    /// `halterio-engine 0.4.0` → `0.4.0`.
    Version(&'a str),
}

pub(crate) fn parse_version(stdout: &str) -> Option<Installed<'_>> {
    let line = stdout.trim();
    if line == MISSING_MARKER {
        return Some(Installed::Missing);
    }
    line.strip_prefix("halterio-engine ")
        .map(Installed::Version)
}

pub(crate) fn install_args(distro: &str, dest: &str, top: &str) -> Vec<String> {
    let mut args = in_distro(distro);
    args.extend(["sh", "-c", INSTALL_SCRIPT, "sh", dest, top].map(str::to_owned));
    args
}

/// Read the distro engine's IPC token: where it lives now, else where an
/// engine up to 0.9.2 put it (the distro may still run one mid-update).
pub(crate) fn read_token_args(distro: &str, layout: &Layout) -> Vec<String> {
    let mut args = in_distro(distro);
    args.extend(
        [
            "sh",
            "-c",
            r#"cat "$1" 2>/dev/null || cat "$2""#,
            "sh",
            &layout.ipc_token(),
            &layout.legacy_ipc_token(),
        ]
        .map(str::to_owned),
    );
    args
}

/// `sh -c` script for [`engine_args`]: start in `$1` (the user's home),
/// with `$SHELL` the user's login shell, then run the rest of the
/// arguments. Not `wsl.exe --cd ~`: the inbox wsl.exe of Windows Server 2022
/// (and older Windows 10) fails it with "The system cannot find the file
/// specified", while `--exec` alone works on every version. And `--exec`
/// leaves no login session to set `$SHELL` (on a windows-2022 runner the
/// terminals came up in dash), so it's read from the passwd entry.
const ENGINE_SCRIPT: &str = r#"cd "$1" || exit
shift
login="$(getent passwd "$(id -u)" 2>/dev/null | cut -d: -f7)"
if [ -n "$login" ] && [ -x "$login" ]; then
  SHELL="$login"
  export SHELL
fi
exec "$@""#;

/// The engine's own command line, run from the distro user's `home`, with
/// `linux_path` (the probe's `$PATH` without Windows folders) when known.
pub(crate) fn engine_args(
    distro: &str,
    engine: &str,
    home: &str,
    layout: &Layout,
    ipc_port: u16,
    linux_path: &str,
) -> Vec<String> {
    let mut args = in_distro(distro);
    args.extend(["sh", "-c", ENGINE_SCRIPT, "sh", home, "env"].map(str::to_owned));
    if !linux_path.is_empty() {
        args.push(format!("PATH={linux_path}"));
    }
    args.push(format!("HALTERIO_DATA_DIR={}", layout.data_dir()));
    args.push(format!("HALTERIO_IPC_PORT={ipc_port}"));
    args.push(format!("HALTERIO_DEVICE_NAME={distro} (WSL)"));
    args.push(engine.to_owned());
    args
}

/// wsl.exe's own messages are UTF-16LE whatever the console says; what the
/// distro's programs print is UTF-8. Mixed in one stream or file, dropping
/// the NULs leaves both readable.
pub(crate) fn readable(bytes: &[u8]) -> String {
    let bytes: Vec<u8> = bytes.iter().copied().filter(|b| *b != 0).collect();
    String::from_utf8_lossy(&bytes)
        .trim_start_matches(['\u{feff}', '\u{fffd}'])
        .to_owned()
}

#[cfg(windows)]
pub(crate) use windows::*;

#[cfg(windows)]
mod windows {
    use std::os::windows::process::CommandExt as _;
    use std::path::Path;
    use std::time::Duration;

    use tokio::io::AsyncWriteExt as _;

    /// CREATE_NO_WINDOW: the engine has no console for wsl.exe to share.
    const NO_WINDOW: u32 = 0x0800_0000;

    pub(crate) struct Output {
        pub stdout: String,
    }

    /// Run `wsl.exe <args>`, feeding it `stdin` when given, and fail unless it
    /// exits 0 within `timeout`.
    pub(crate) async fn run(
        args: &[String],
        stdin: Option<&Path>,
        timeout: Duration,
    ) -> Result<Output, String> {
        let exe = super::super::distros::wsl_exe().ok_or("WSL is not installed")?;
        let mut command = tokio::process::Command::new(exe);
        command
            .args(args)
            // Newer wsl.exe prints its own messages in UTF-8 with this.
            .env("WSL_UTF8", "1")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        command.as_std_mut().creation_flags(NO_WINDOW);
        command.stdin(if stdin.is_some() {
            std::process::Stdio::piped()
        } else {
            std::process::Stdio::null()
        });
        let work = async {
            let mut child = command
                .spawn()
                .map_err(|error| format!("couldn't run wsl.exe: {error}"))?;
            if let (Some(path), Some(mut pipe)) = (stdin, child.stdin.take()) {
                let mut file = tokio::fs::File::open(path)
                    .await
                    .map_err(|error| format!("couldn't read {}: {error}", path.display()))?;
                tokio::io::copy(&mut file, &mut pipe)
                    .await
                    .map_err(|error| format!("couldn't send the engine to WSL: {error}"))?;
                pipe.shutdown().await.ok();
            }
            child
                .wait_with_output()
                .await
                .map_err(|error| format!("wsl.exe failed: {error}"))
        };
        let output = tokio::time::timeout(timeout, work)
            .await
            .map_err(|_| format!("wsl.exe didn't finish within {} seconds", timeout.as_secs()))??;
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = super::readable(&output.stderr);
        if !output.status.success() {
            let detail = if stderr.trim().is_empty() {
                super::readable(&output.stdout)
            } else {
                stderr
            };
            return Err(format!(
                "wsl.exe exited with {}: {}",
                output.status,
                detail.trim()
            ));
        }
        Ok(Output { stdout })
    }

    /// Start the engine so it outlives this one (an engine restart or update
    /// reconnects to it), with wsl.exe's output in `log`.
    pub(crate) fn spawn_engine(
        args: &[String],
        log: &Path,
    ) -> std::io::Result<std::process::Child> {
        use windows_sys::Win32::System::Threading::{
            CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP,
        };
        let exe = super::super::distros::wsl_exe().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "WSL is not installed")
        })?;
        if let Some(dir) = log.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let file = std::fs::File::create(log)?;
        let mut command = std::process::Command::new(exe);
        command
            .args(args)
            .env("WSL_UTF8", "1")
            .stdin(std::process::Stdio::null())
            .stdout(file.try_clone()?)
            .stderr(file);
        // As crate::managed::spawn_detached: leave a kill-on-close job when
        // the job allows it, else stay in it.
        let detached = NO_WINDOW | CREATE_NEW_PROCESS_GROUP;
        command.creation_flags(detached | CREATE_BREAKAWAY_FROM_JOB);
        match command.spawn() {
            Ok(child) => Ok(child),
            Err(_) => {
                command.creation_flags(detached);
                command.spawn()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_layout_lives_under_the_users_home() {
        let layout = Layout::new("/home/me/");
        assert_eq!(
            layout.app_dir("0.5.0"),
            "/home/me/.halterio/wsl-host/app/0.5.0"
        );
        assert_eq!(
            layout.engine("0.5.0"),
            "/home/me/.halterio/wsl-host/app/0.5.0/halterio-engine"
        );
        assert_eq!(layout.data_dir(), "/home/me/.halterio/wsl-host/data");
        assert_eq!(
            layout.ipc_token(),
            "/home/me/.halterio/wsl-host/data/ipc/ipc-token"
        );
        assert_eq!(
            read_token_args("Ubuntu", &layout)[3..],
            [
                "sh",
                "-c",
                r#"cat "$1" 2>/dev/null || cat "$2""#,
                "sh",
                "/home/me/.halterio/wsl-host/data/ipc/ipc-token",
                "/home/me/.halterio/wsl-host/data/ipc-token",
            ]
        );
    }

    #[test]
    fn the_tarball_matches_the_linux_engine_package_name() {
        assert_eq!(
            tarball("0.5.1", "aarch64"),
            (
                "halterio-0.5.1-linux-aarch64-engine.tar.gz".into(),
                "halterio-0.5.1-linux-aarch64-engine".into()
            )
        );
    }

    #[test]
    fn the_probe_reads_only_what_follows_its_marker() {
        let out = "wsl: a warning about localhost\nhalterio-wsl-probe\n/home/me\nx86_64\n\
                   glibc 2.35\n/mnt/c/\n/usr/local/bin:/usr/bin:/mnt/c/WINDOWS:/mnt/c/Users/me/AppData/Roaming/npm:/home/me/.local/bin\n";
        assert_eq!(
            parse_probe(out),
            Some(Probe {
                home: "/home/me".into(),
                arch: "x86_64".into(),
                glibc: Some((2, 35)),
                linux_path: "/usr/local/bin:/usr/bin:/home/me/.local/bin".into(),
            })
        );
        // An older answer (no glibc, root or PATH lines) still parses.
        assert_eq!(
            parse_probe("halterio-wsl-probe\n/home/me\nx86_64\n"),
            Some(Probe {
                home: "/home/me".into(),
                arch: "x86_64".into(),
                glibc: None,
                linux_path: String::new(),
            })
        );
        // musl (no glibc line), and wsl.conf's `root = /windir/`.
        let alpine =
            "halterio-wsl-probe\n/root\nx86_64\n\n/windir/c/\n/bin:/windir/d/tools:/mnt/data\n";
        let probe = parse_probe(alpine).unwrap();
        assert_eq!(probe.glibc, None);
        assert_eq!(probe.linux_path, "/bin:/mnt/data");
        assert_eq!(parse_probe("/home/me\nx86_64\n"), None);
        assert_eq!(parse_probe("halterio-wsl-probe\nrelative\nx86_64\n"), None);
        assert_eq!(parse_probe("halterio-wsl-probe\n/root\n"), None);
    }

    #[test]
    fn glibc_versions_read_as_numbers() {
        assert_eq!(parse_glibc("glibc 2.39"), Some((2, 39)));
        assert_eq!(parse_glibc("glibc 2.31-0ubuntu9"), Some((2, 31)));
        assert_eq!(parse_glibc(""), None);
        assert_eq!(parse_glibc("musl"), None);
    }

    #[test]
    fn only_drive_letter_folders_are_windows_ones() {
        let path = "/usr/bin:/mnt/c:/mnt/c/Program Files/nodejs/:/mnt/wsl/x:/mnt/data/bin:/mnt/z/x::/opt/bin";
        assert_eq!(
            without_windows_folders(path, "/mnt/"),
            "/usr/bin:/mnt/wsl/x:/mnt/data/bin:/opt/bin"
        );
    }

    #[test]
    fn the_probe_passes_its_marker_as_an_argument() {
        let args = probe_args("Ubuntu");
        assert_eq!(&args[..5], ["-d", "Ubuntu", "--exec", "sh", "-c"]);
        assert_eq!(args[5], PROBE_SCRIPT);
        assert_eq!(&args[6..], ["sh", PROBE_MARKER]);
    }

    #[test]
    fn the_version_is_the_engines_own() {
        assert_eq!(
            parse_version("halterio-engine 0.5.0\n"),
            Some(Installed::Version("0.5.0"))
        );
        assert_eq!(
            parse_version("halterio-engine-missing\n"),
            Some(Installed::Missing)
        );
        assert_eq!(parse_version("halterio 0.5.0"), None);
        assert_eq!(
            version_args("Ubuntu", "/e"),
            [
                "-d",
                "Ubuntu",
                "--exec",
                "sh",
                "-c",
                VERSION_SCRIPT,
                "sh",
                "/e"
            ]
        );
    }

    #[test]
    fn install_and_engine_commands_keep_values_out_of_scripts() {
        let args = install_args(
            "Ubuntu",
            "/home/me/x y/app/0.5.0",
            "halterio-0.5.0-linux-x86_64",
        );
        assert_eq!(args[5], INSTALL_SCRIPT);
        assert_eq!(
            &args[6..],
            [
                "sh",
                "/home/me/x y/app/0.5.0",
                "halterio-0.5.0-linux-x86_64"
            ]
        );

        let layout = Layout::new("/home/me");
        assert_eq!(
            engine_args(
                "Ubuntu-24.04",
                "/home/me/e",
                "/home/me",
                &layout,
                41000,
                "/usr/bin:/bin"
            ),
            [
                "-d",
                "Ubuntu-24.04",
                "--exec",
                "sh",
                "-c",
                ENGINE_SCRIPT,
                "sh",
                "/home/me",
                "env",
                "PATH=/usr/bin:/bin",
                "HALTERIO_DATA_DIR=/home/me/.halterio/wsl-host/data",
                "HALTERIO_IPC_PORT=41000",
                "HALTERIO_DEVICE_NAME=Ubuntu-24.04 (WSL)",
                "/home/me/e",
            ]
        );
        assert_eq!(
            read_token_args("Ubuntu", &Layout::new("/home/me"))[..3],
            ["-d", "Ubuntu", "--exec"]
        );
    }

    #[test]
    fn wsl_messages_read_whatever_their_encoding() {
        // What the inbox wsl.exe writes for a failed start: UTF-16LE.
        let utf16: Vec<u8> = "\u{feff}The system cannot find the file specified.\r\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(
            readable(&utf16).trim(),
            "The system cannot find the file specified."
        );
        assert_eq!(readable("héllo\n".as_bytes()), "héllo\n");
    }

    /// The scripts run under a real `sh` on Unix, with the same arguments
    /// wsl.exe would pass.
    #[cfg(unix)]
    #[test]
    fn the_scripts_work_under_sh() {
        let out = std::process::Command::new("sh")
            .args(["-c", PROBE_SCRIPT, "sh", PROBE_MARKER])
            .output()
            .unwrap();
        let probe = parse_probe(&String::from_utf8_lossy(&out.stdout)).unwrap();
        assert!(probe.home.starts_with('/'));

        // The engine starts in the home it's given, with its arguments intact.
        let home = tempfile::tempdir().unwrap();
        let out = std::process::Command::new("sh")
            .args(["-c", ENGINE_SCRIPT, "sh"])
            .arg(home.path())
            .args([
                "env",
                "W6=a b",
                "sh",
                "-c",
                "pwd; echo \"$W6\"; echo \"$SHELL\"",
            ])
            // As under `wsl.exe --exec`: whatever `$SHELL` is, not the login one.
            .env("SHELL", "/nonexistent/sh")
            .output()
            .unwrap();
        assert!(out.status.success());
        let printed = String::from_utf8_lossy(&out.stdout);
        let mut lines = printed.lines();
        assert_eq!(
            std::fs::canonicalize(lines.next().unwrap()).unwrap(),
            std::fs::canonicalize(home.path()).unwrap()
        );
        assert_eq!(lines.next(), Some("a b"));
        let login = std::process::Command::new("sh")
            .args(["-c", r#"getent passwd "$(id -u)" | cut -d: -f7"#])
            .output()
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
            .unwrap_or_default();
        if std::path::Path::new(&login).is_file() {
            assert_eq!(lines.next(), Some(login.as_str()));
        }

        let dir = tempfile::tempdir().unwrap();
        let top = "halterio-9.9.9-linux-x86_64-engine";
        let src = dir.path().join("src").join(top);
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            src.join("halterio-engine"),
            "#!/bin/sh\necho halterio-engine 9.9.9\n",
        )
        .unwrap();
        std::fs::write(src.join("LICENSE"), "not wanted").unwrap();
        let tarball = dir.path().join("t.tar.gz");
        let status = std::process::Command::new("tar")
            .arg("-czf")
            .arg(&tarball)
            .arg("-C")
            .arg(dir.path().join("src"))
            .arg(top)
            .status()
            .unwrap();
        assert!(status.success());
        let dest = dir.path().join("home dir/app/9.9.9");
        // An older, half-written install is replaced.
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::write(dest.join("stale"), "").unwrap();
        let status = std::process::Command::new("sh")
            .args(["-c", INSTALL_SCRIPT, "sh"])
            .arg(&dest)
            .arg(top)
            .stdin(std::fs::File::open(&tarball).unwrap())
            .status()
            .unwrap();
        assert!(status.success());
        let mut names: Vec<_> = std::fs::read_dir(&dest)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["halterio-engine"]);
        let version = |engine: &std::path::Path| {
            let out = std::process::Command::new("sh")
                .args(["-c", VERSION_SCRIPT, "sh"])
                .arg(engine)
                .output()
                .unwrap();
            (
                out.status.success(),
                String::from_utf8_lossy(&out.stdout).into_owned(),
            )
        };
        let (ok, out) = version(&dest.join("halterio-engine"));
        assert!(ok);
        assert_eq!(parse_version(&out), Some(Installed::Version("9.9.9")));
        let (ok, out) = version(&dest.join("nothing-here"));
        assert!(ok);
        assert_eq!(parse_version(&out), Some(Installed::Missing));
        // An engine that's there but won't start fails, like one built for a
        // newer glibc.
        let broken = dest.join("broken");
        std::fs::write(
            &broken,
            "#!/bin/sh\necho 'GLIBC_2.39 not found' >&2\nexit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(&broken, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        assert!(!version(&broken).0);
        // No staging directory is left behind.
        let leftovers: Vec<_> = std::fs::read_dir(dest.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(leftovers, [std::ffi::OsString::from("9.9.9")]);
    }
}
