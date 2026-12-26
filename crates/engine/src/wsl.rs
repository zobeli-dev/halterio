//! WSL on Windows (docs/design/wsl.md): each distro becomes a device of its
//! own by running the Linux `halterio-engine` and pairing with this engine
//! over loopback.
//!
//! - [`distros`]: finding `wsl.exe` and parsing `wsl.exe --list --verbose`.
//! - [`paths`]: `\\wsl.localhost\<distro>\…` ↔ `(distro, /…)`.
//! - `host`: [`WslHosts`], one supervisor task per distro the user turned on:
//!   install (`install`, `launch`), start, pair (`pairing`), reconnect.
//! - `store`: `{data_dir}/wsl/distros.json`.
//!
//! The parsers and the pairing are platform-neutral and tested everywhere;
//! only running `wsl.exe` is Windows-only.

pub mod distros;
mod host;
// Their callers run wsl.exe, so off Windows only tests use them.
#[cfg_attr(not(windows), allow(dead_code))]
mod install;
#[cfg_attr(not(windows), allow(dead_code))]
mod launch;
#[cfg_attr(not(windows), allow(dead_code))]
mod pairing;
pub mod paths;
mod store;

use halterio_rpc::methods;

pub use distros::{Distro, DistroState};
pub use host::{DistroView, Overview, Status, WslHosts};
pub use install::ENGINE_OVERRIDE_ENV;

/// Whether `method` is one of these. All are local only: never forwarded,
/// refused over the relay and over Direct Link.
pub fn handles(method: &str) -> bool {
    matches!(
        method,
        methods::LIST_WSL_DISTROS | methods::WATCH_WSL_DISTROS | methods::SET_WSL_DISTRO_ENABLED
    )
}
