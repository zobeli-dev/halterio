//! What this machine can run: iOS Simulators need macOS with Xcode, Android
//! Emulators need the SDK's Platform-Tools, Emulator and Command-line Tools.
//! The reasons are shown in the setup step as they are, so each says what to
//! install and where.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{PlatformSupport, SimulatorPlatform};

/// An Android SDK and which of the pieces the hub needs are in it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AndroidSdk {
    pub root: Option<PathBuf>,
    pub adb: bool,
    pub emulator: bool,
    pub avdmanager: bool,
    /// Only the deprecated `tools/bin/avdmanager`, which recent SDKs reject.
    pub legacy_avdmanager: bool,
}

impl AndroidSdk {
    pub fn emulator_path(&self) -> Option<PathBuf> {
        let root = self.root.as_ref()?;
        self.emulator
            .then(|| root.join("emulator").join(exe("emulator")))
    }
}

fn exe(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

/// Find the SDK: `ANDROID_HOME`/`ANDROID_SDK_ROOT`, then the locations
/// Android Studio uses, then an `adb` on PATH (resolved through symlinks).
pub fn android_sdk(env: &impl Fn(&str) -> Option<String>) -> AndroidSdk {
    let explicit = env("ANDROID_HOME")
        .or_else(|| env("ANDROID_SDK_ROOT"))
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    let inspect = |root: &Path| -> Option<AndroidSdk> {
        let adb = root.join("platform-tools").join(exe("adb")).is_file();
        let emulator = root.join("emulator").join(exe("emulator")).is_file();
        if explicit.is_none() && !adb && !emulator {
            return None;
        }
        let avdmanager_name = if cfg!(windows) {
            "avdmanager.bat"
        } else {
            "avdmanager"
        };
        let avdmanager = root
            .join("cmdline-tools")
            .join("latest")
            .join("bin")
            .join(avdmanager_name)
            .is_file();
        let legacy_avdmanager = !avdmanager
            && root
                .join("tools")
                .join("bin")
                .join(avdmanager_name)
                .is_file();
        Some(AndroidSdk {
            root: Some(root.to_path_buf()),
            adb,
            emulator,
            avdmanager,
            legacy_avdmanager,
        })
    };
    if let Some(root) = &explicit {
        return inspect(Path::new(root)).unwrap_or_default();
    }
    let home = env("HOME")
        .or_else(|| env("USERPROFILE"))
        .unwrap_or_default();
    let home = PathBuf::from(home);
    let local_app_data = env("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join("AppData").join("Local"));
    for root in [
        home.join("Library").join("Android").join("sdk"),
        home.join("Android").join("Sdk"),
        local_app_data.join("Android").join("Sdk"),
    ] {
        if let Some(sdk) = inspect(&root) {
            return sdk;
        }
    }
    // PATH entries can be slow to stat (network shares): only after the
    // standard locations miss.
    let path = env("PATH").or_else(|| env("Path")).unwrap_or_default();
    for dir in std::env::split_paths(&path) {
        let adb = dir.join(exe("adb"));
        if !adb.is_file() {
            continue;
        }
        let resolved = std::fs::canonicalize(&adb).unwrap_or(adb);
        if let Some(root) = resolved.parent().and_then(Path::parent)
            && let Some(sdk) = inspect(root)
        {
            return sdk;
        }
    }
    AndroidSdk::default()
}

/// Why Android Emulators cannot run here, or `None` when they can.
pub fn android_reason(sdk: &AndroidSdk) -> Option<String> {
    let Some(root) = &sdk.root else {
        return Some(
            "Android SDK was not found. Install it with Android Studio or set ANDROID_HOME to \
             your SDK directory."
                .into(),
        );
    };
    let root = root.display();
    if !sdk.adb {
        return Some(format!(
            "Android SDK Platform-Tools are missing from {root}. Install them in Android \
             Studio's SDK Manager."
        ));
    }
    if !sdk.emulator {
        return Some(format!(
            "Android Emulator is missing from {root}. Install it in Android Studio's SDK Manager."
        ));
    }
    if !sdk.avdmanager {
        if sdk.legacy_avdmanager {
            return Some(format!(
                "The Android SDK command-line tools in {root} are an older, unsupported version. \
                 Install Android SDK Command-line Tools (latest) in Android Studio's SDK Manager \
                 under SDK Tools."
            ));
        }
        return Some(format!(
            "Android SDK Command-line Tools (latest) are missing from {root}. Install them in \
             Android Studio's SDK Manager."
        ));
    }
    None
}

/// Why iOS Simulators cannot run here, or `None` when they can. `simctl`
/// resolving is what proves Xcode (not just the command line tools stub).
pub async fn ios_reason() -> Option<String> {
    if !cfg!(target_os = "macos") {
        return Some("iOS Simulators need macOS with Xcode.".into());
    }
    let mut cmd = tokio::process::Command::new("/usr/bin/xcrun");
    cmd.args(["--find", "simctl"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    match tokio::time::timeout(Duration::from_secs(10), cmd.status()).await {
        Ok(Ok(status)) if status.success() => None,
        _ => Some(
            "Xcode was not found. Install Xcode from the App Store, open it once, and choose it \
             in Xcode → Settings → Locations → Command Line Tools."
                .into(),
        ),
    }
}

/// Both platforms, iOS first.
pub async fn platforms(sdk: &AndroidSdk) -> Vec<PlatformSupport> {
    let ios = ios_reason().await;
    let android = android_reason(sdk);
    vec![
        PlatformSupport {
            platform: SimulatorPlatform::Ios,
            available: ios.is_none(),
            reason: ios,
        },
        PlatformSupport {
            platform: SimulatorPlatform::Android,
            available: android.is_none(),
            reason: android,
        },
    ]
}
