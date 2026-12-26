//! Drives [agent-desktop](https://github.com/vercel-labs/agent-desktop), the
//! Vercel Labs CLI Halterio ships beside its engine: it reads and operates
//! desktop apps through the OS accessibility tree on macOS, Windows and Linux.
//!
//! The CLI runs as its own process rather than being linked in. It talks to
//! native accessibility APIs that can hang on an unresponsive app, it keeps
//! native objects alive in a private host process on macOS, and upstream
//! publishes no crates and releases often. A separate process can be killed on
//! a deadline and swapped by changing one pinned version
//! (`dist/agent-desktop/pin.txt`).
//!
//! This crate only knows the CLI: where it is ([`Sidecar::locate`]), how to run
//! it ([`Sidecar::run`]), the requests agents may make ([`plan`]) and what an
//! agent has seen so far ([`Session`]). It has no Halterio dependencies, so it
//! builds and tests alone. The rules (the user's switch, one agent at a time,
//! protected apps) are the engine's: `halterio_engine::computer_use::desktop_tool`.
//!
//! Agents never reach the CLI's arguments. [`plan`] builds every argv from
//! typed fields, so a value can't become a flag such as `--force` (end a
//! process, or send a shortcut the CLI flags as dangerous). `--headed` appears
//! only in a plan that says it's physical.

mod plan;
mod run;
mod session;

pub use plan::{Kind, MAX_STEPS, MAX_WAIT_MS, Plan, Target, plan, steps};
pub use run::{ENV_OVERRIDE, Envelope, RunError, Sidecar};
pub use session::{App, Session, apps_in, matching, windows_in};

/// The pinned release: its version and each target's archive checksum. The
/// packaging scripts download from this file; see `scripts/fetch-agent-desktop.sh`.
pub const PIN: &str = include_str!("../../../dist/agent-desktop/pin.txt");

/// The pinned version.
pub fn pinned_version() -> &'static str {
    PIN.lines()
        .find_map(|line| line.strip_prefix("version "))
        .map(str::trim)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pin_names_a_version_and_a_checksum_for_every_shipped_target() {
        assert!(!pinned_version().is_empty());
        for target in [
            "aarch64-apple-darwin",
            "x86_64-apple-darwin",
            "aarch64-unknown-linux-gnu",
            "x86_64-unknown-linux-gnu",
            "aarch64-pc-windows-msvc",
            "x86_64-pc-windows-msvc",
        ] {
            let checksum = PIN
                .lines()
                .find_map(|line| line.strip_prefix(&format!("{target} ")))
                .unwrap_or_else(|| panic!("no checksum for {target}"));
            assert_eq!(checksum.trim().len(), 64, "{target}");
            assert!(checksum.trim().chars().all(|c| c.is_ascii_hexdigit()));
        }
    }
}
