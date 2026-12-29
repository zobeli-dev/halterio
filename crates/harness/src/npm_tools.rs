//! Pinned npm tools Halterio runs itself, outside any agent (the device hub,
//! `halterio_engine::devices`). They install exactly like the managed ACP
//! adapters (`adapter_install`): once, atomically, into Halterio's own prefix
//! with its own npm cache, and then run as `node <entry>` with no npm in the
//! way.

use std::path::PathBuf;

use crate::HarnessError;
use crate::adapter_install::{self, NpmPin};

/// One pinned package and the bin entry to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NpmTool {
    pub package: &'static str,
    pub version: &'static str,
    pub bin: &'static str,
}

impl NpmTool {
    pub(crate) fn pin(&self) -> NpmPin {
        NpmPin {
            name: self.package,
            version: self.version,
        }
    }
}

/// The bin entry of a completed install of exactly this version.
pub fn installed(tool: &NpmTool) -> Option<PathBuf> {
    adapter_install::installed_entry(&tool.pin(), tool.bin)
}

/// Whether npm can be found (PATH, the login shell's PATH, version managers).
pub fn npm_available() -> bool {
    adapter_install::find_npm().is_some()
}

/// Install the pinned package unless it already is; returns its bin entry.
pub async fn ensure(tool: &NpmTool, display_name: &str) -> Result<PathBuf, HarnessError> {
    adapter_install::ensure_installed(tool.pin(), tool.bin, display_name).await
}

/// How to run an installed entry: `(node, [entry])` for JavaScript.
pub fn launch(entry: &std::path::Path) -> Result<(PathBuf, Vec<String>), HarnessError> {
    adapter_install::launch_for_entry(entry)
}

/// The PATH the user's own sessions get (the login shell's on Unix, the
/// persisted user and machine PATH on Windows).
pub fn user_path() -> Option<std::ffi::OsString> {
    crate::shell_env::user_path()
}

/// An executable on PATH, the login shell's PATH or a version manager's dirs.
pub fn find_executable(name: &str) -> Option<PathBuf> {
    crate::executable::find_on_paths(name, Vec::new())
}
