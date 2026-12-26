//! Put this version's Linux engine inside a distro (design §2.3).

/// Development builds have no published tarball: point this at a
/// `halterio-engine` built inside the distro (a Linux path).
pub const ENGINE_OVERRIDE_ENV: &str = "HALTERIO_WSL_ENGINE";

/// The engine tarballs' architectures.
const ARCHES: [&str; 2] = ["x86_64", "aarch64"];

/// The `HALTERIO_WSL_ENGINE` override, when set.
pub(crate) fn engine_override() -> Option<String> {
    std::env::var(ENGINE_OVERRIDE_ENV)
        .ok()
        .map(|path| path.trim().to_owned())
        .filter(|path| !path.is_empty())
}

pub(crate) fn supported_arch(arch: &str) -> Result<(), String> {
    if ARCHES.contains(&arch) {
        Ok(())
    } else {
        Err(format!(
            "Halterio has no Linux engine for {arch}; WSL needs x86_64 or aarch64"
        ))
    }
}

/// The oldest glibc the released Linux engine runs on: the one on the
/// runner of release.yml's `linux-engine` job (Ubuntu 22.04). The engine has
/// its own tarball for this: the full Linux app is built on 24.04 and needs
/// glibc 2.39 (`.github/workflows/release.yml`).
pub const MIN_GLIBC: (u32, u32) = (2, 35);

/// Why the released engine can't run in a distro with `glibc`, if it can't.
/// Checked before anything is downloaded.
pub(crate) fn glibc_problem(distro: &str, glibc: Option<(u32, u32)>) -> Option<String> {
    let (min_major, min_minor) = MIN_GLIBC;
    match glibc {
        None => Some(format!(
            "{distro} has no glibc (Alpine and other musl distros can't run Halterio's \
             Linux engine). Use a distro such as Ubuntu 22.04 or newer."
        )),
        Some((major, minor)) if (major, minor) < MIN_GLIBC => Some(format!(
            "Halterio's Linux engine needs glibc {min_major}.{min_minor} or newer, and \
             {distro} has {major}.{minor}. Upgrade the distro (Ubuntu 22.04 or newer \
             works) and turn it on again."
        )),
        Some(_) => None,
    }
}

/// An engine that's installed but won't start: the error, with the reason
/// wsl.exe printed (a missing `GLIBC_2.39`, say). It isn't downloaded again,
/// which would fail the same way every minute.
pub(crate) fn wont_start_message(distro: &str, detail: &str) -> String {
    let detail = detail.trim();
    // The loader names every missing version (`GLIBC_2.38`, `GLIBC_2.39`):
    // the newest is the one needed.
    let glibc = detail
        .split(|c: char| c.is_whitespace() || c == '`' || c == '\'')
        .filter_map(|word| word.strip_prefix("GLIBC_"))
        .filter_map(|version| {
            let (major, minor) = version.split_once('.')?;
            Some((major.parse::<u32>().ok()?, minor.parse::<u32>().ok()?))
        })
        .max();
    match glibc {
        Some((major, minor)) => format!(
            "Halterio's engine in {distro} needs glibc {major}.{minor}, newer than the \
             distro has. Upgrade the distro and turn it on again."
        ),
        None => format!("Halterio's engine in {distro} doesn't start: {detail}"),
    }
}

/// Why `file` from the release list can't be installed, if it can't: it
/// isn't there, or it has no checksum. Releases before 0.5.1 have no
/// standalone engine tarball, only the full Linux app (glibc 2.39), which
/// isn't installed in its place.
pub(crate) fn release_file_problem(
    version: &str,
    file: &str,
    files: &std::collections::BTreeMap<String, halterio_update::FileMeta>,
) -> Option<String> {
    match files.get(file) {
        None => Some(format!(
            "Halterio {version}'s release has no Linux engine for WSL ({file}); \
             releases before 0.5.1 don't have one. Update Halterio and turn the distro \
             on again. For a development build, build halterio-engine inside the distro \
             and set {ENGINE_OVERRIDE_ENV} to its Linux path for the Windows engine."
        )),
        Some(meta) if meta.sha256.is_none() => Some(format!(
            "{file} has no checksum in Halterio's release list, so it isn't installed"
        )),
        Some(_) => None,
    }
}

pub(crate) fn no_release_message(version: &str) -> String {
    format!(
        "Halterio {version} has no published Linux engine to install in WSL. \
         For a development build, build halterio-engine inside the distro \
         (cargo build -p halterio --bin halterio-engine) and set \
         {ENGINE_OVERRIDE_ENV} to its Linux path for the Windows engine."
    )
}

#[cfg(windows)]
pub(crate) use windows::ensure;

#[cfg(windows)]
mod windows {
    use std::path::Path;
    use std::time::Duration;

    use super::super::launch::{self, Layout};

    /// A distro may need to boot for the first `wsl.exe` call.
    const VERSION_TIMEOUT: Duration = Duration::from_secs(120);
    /// Unpacking a ~100 MB tarball through wsl.exe's stdin.
    const INSTALL_TIMEOUT: Duration = Duration::from_secs(600);

    /// The version of the engine at `engine`: `Ok(None)` when there's none
    /// (or another build), `Err` when it's there but doesn't start.
    async fn installed_version(distro: &str, engine: &str) -> Result<Option<String>, String> {
        let output = launch::run(&launch::version_args(distro, engine), None, VERSION_TIMEOUT)
            .await
            .map_err(|error| super::wont_start_message(distro, &error))?;
        Ok(match launch::parse_version(&output.stdout) {
            Some(launch::Installed::Version(found)) => Some(found.to_owned()),
            Some(launch::Installed::Missing) | None => None,
        })
    }

    /// The engine to run in `distro`: the override, or this version's,
    /// downloaded and unpacked when it isn't there yet.
    pub(crate) async fn ensure(
        distro: &str,
        layout: &Layout,
        probe: &launch::Probe,
        edge_url: Option<&str>,
        data_dir: &Path,
    ) -> Result<String, String> {
        if let Some(engine) = super::engine_override() {
            return Ok(engine);
        }
        if let Some(problem) = super::glibc_problem(distro, probe.glibc) {
            return Err(problem);
        }
        let version = env!("CARGO_PKG_VERSION");
        let engine = layout.engine(version);
        if installed_version(distro, &engine).await?.as_deref() == Some(version) {
            return Ok(engine);
        }
        let arch = probe.arch.as_str();
        super::supported_arch(arch)?;
        let edge_url = edge_url.ok_or_else(|| super::no_release_message(version))?;
        let manifest = halterio_update::fetch_manifest_for(edge_url, version)
            .await
            .map_err(|error| format!("couldn't read Halterio's release list: {error:#}"))?
            .ok_or_else(|| super::no_release_message(version))?;
        let (file, top) = launch::tarball(version, arch);
        if let Some(problem) = super::release_file_problem(version, &file, &manifest.files) {
            return Err(problem);
        }
        let downloads = data_dir.join("wsl").join("downloads");
        tokio::fs::create_dir_all(&downloads)
            .await
            .map_err(|error| format!("couldn't create {}: {error}", downloads.display()))?;
        let tarball = downloads.join(&file);
        halterio_update::download_release_file(edge_url, &manifest, &file, &tarball)
            .await
            .map_err(|error| format!("couldn't download {file}: {error:#}"))?;
        let unpacked = launch::run(
            &launch::install_args(distro, &layout.app_dir(version), &top),
            Some(&tarball),
            INSTALL_TIMEOUT,
        )
        .await;
        let _ = tokio::fs::remove_file(&tarball).await;
        unpacked.map_err(|error| format!("couldn't unpack the engine in {distro}: {error}"))?;
        match installed_version(distro, &engine).await? {
            Some(found) if found == version => Ok(engine),
            found => Err(format!(
                "the engine unpacked in {distro} reports {found:?}, expected {version}"
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_released_architectures_are_supported() {
        assert!(supported_arch("x86_64").is_ok());
        assert!(supported_arch("aarch64").is_ok());
        let error = supported_arch("armv7l").unwrap_err();
        assert!(error.contains("armv7l"), "{error}");
    }

    #[test]
    fn the_missing_release_message_says_how_to_use_a_dev_build() {
        let message = no_release_message("0.5.0-dev");
        assert!(message.contains("0.5.0-dev"));
        assert!(message.contains(ENGINE_OVERRIDE_ENV));
    }

    #[test]
    fn an_old_or_missing_glibc_is_refused_before_downloading() {
        assert_eq!(glibc_problem("Ubuntu", Some(MIN_GLIBC)), None);
        // Ubuntu 22.04 and Debian 12 run the engine built on 22.04.
        assert_eq!(glibc_problem("Ubuntu-22.04", Some((2, 35))), None);
        assert_eq!(glibc_problem("Debian", Some((2, 36))), None);
        assert_eq!(glibc_problem("Ubuntu", Some((2, 39))), None);
        assert_eq!(glibc_problem("Ubuntu", Some((3, 0))), None);
        let old = glibc_problem("Ubuntu-20.04", Some((2, 31))).unwrap();
        assert!(old.contains("2.31") && old.contains("2.35"), "{old}");
        assert!(old.contains("Ubuntu 22.04"), "{old}");
        let musl = glibc_problem("Alpine", None).unwrap();
        assert!(musl.contains("musl"), "{musl}");
    }

    #[test]
    fn a_release_without_the_engine_tarball_installs_nothing() {
        use halterio_update::FileMeta;
        let (file, _) = super::super::launch::tarball("0.5.1", "x86_64");
        let sha = |sha256: Option<&str>| FileMeta {
            sha256: sha256.map(str::to_owned),
        };
        // 0.5.0's list: the full app tarball, no engine tarball.
        let old = std::collections::BTreeMap::from([(
            "halterio-0.5.1-linux-x86_64.tar.gz".to_owned(),
            sha(Some("abc")),
        )]);
        let missing = release_file_problem("0.5.1", &file, &old).unwrap();
        assert!(
            missing.contains(&file)
                && missing.contains("Update Halterio")
                && missing.contains(ENGINE_OVERRIDE_ENV),
            "{missing}"
        );
        let unchecked = std::collections::BTreeMap::from([(file.clone(), sha(None))]);
        let unchecked = release_file_problem("0.5.1", &file, &unchecked).unwrap();
        assert!(unchecked.contains("no checksum"), "{unchecked}");
        let ok = std::collections::BTreeMap::from([(file.clone(), sha(Some("abc")))]);
        assert_eq!(release_file_problem("0.5.1", &file, &ok), None);
    }

    #[test]
    fn an_engine_that_wont_start_says_why() {
        // What wsl.exe relays from Ubuntu 22.04 running a 24.04 build.
        let detail = "wsl.exe exited with exit code: 1: /home/me/.halterio/wsl-host/app/0.4.0/\
                      halterio-engine: /lib/x86_64-linux-gnu/libc.so.6: version `GLIBC_2.38' \
                      not found (required by /home/me/.halterio/wsl-host/app/0.4.0/halterio-engine)\n\
                      /home/me/.halterio/wsl-host/app/0.4.0/halterio-engine: \
                      /lib/x86_64-linux-gnu/libc.so.6: version `GLIBC_2.39' not found";
        let message = wont_start_message("Ubuntu", detail);
        assert!(message.contains("needs glibc 2.39"), "{message}");
        let other = wont_start_message("Ubuntu", "Exec format error");
        assert!(other.ends_with("Exec format error"), "{other}");
    }
}
