//! `opencode auth login` for Settings → Accounts (docs/design/agent-sign-in.md
//! §3.3): OpenCode signs itself in, into a throwaway home, and Halterio only
//! carries the page it prints and the answers its prompts need.

use std::path::Path;

use crate::HarnessError;
use crate::process::Command;

/// Variables that would point the login at another config or credential
/// source than the throwaway home.
const SCRUBBED_ENV: &[&str] = &[
    "OPENCODE_AUTH_CONTENT",
    "OPENCODE_CONFIG",
    "OPENCODE_CONFIG_CONTENT",
    "OPENCODE_CONFIG_DIR",
];

/// The user's `opencode auth login -p <provider> [-m <method>]`, signing into
/// `home` ([`apply_login_args`]). Uses the harness's own resolution and child
/// PATH, so the sign-in runs the binary chats run. The caller owns stdio and
/// cancellation.
pub fn login_command(
    home: &Path,
    provider: &str,
    method: Option<&str>,
) -> Result<Command, HarnessError> {
    let exe = super::resolve_opencode_executable()
        .ok_or_else(|| HarnessError::NotInstalled(super::INSTALL_HINT.into()))?;
    let mut cmd = Command::new(&exe);
    crate::compose_child_path(&mut cmd, &exe);
    apply_login_args(&mut cmd, home, provider, method);
    Ok(cmd)
}

/// The arguments and environment of [`login_command`], for a command whose
/// binary the caller chose (tests point it at a stand-in CLI). OpenCode keeps
/// its logins in `$XDG_DATA_HOME/opencode/auth.json`
/// ([`login_auth_file`]); its config and state homes move along so the
/// user's plugins and settings can't take part in the sign-in. The cache
/// stays shared: it holds downloads, not logins.
pub fn apply_login_args(cmd: &mut Command, home: &Path, provider: &str, method: Option<&str>) {
    cmd.args(["auth", "login", "--provider", provider]);
    if let Some(method) = method {
        cmd.args(["--method", method]);
    }
    cmd.env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_STATE_HOME", home.join("state"));
    for name in SCRUBBED_ENV {
        cmd.env_remove(name);
    }
}

/// Where a login run by [`login_command`] lands.
pub fn login_auth_file(home: &Path) -> std::path::PathBuf {
    home.join("data").join("opencode").join("auth.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_login_signs_into_the_throwaway_home_only() {
        let home = Path::new("/tmp/login-x");
        let mut cmd = Command::new("opencode");
        apply_login_args(&mut cmd, home, "openai", Some("ChatGPT Pro/Plus (browser)"));
        let std = cmd.as_std_mut();
        let args: Vec<_> = std
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            [
                "auth",
                "login",
                "--provider",
                "openai",
                "--method",
                "ChatGPT Pro/Plus (browser)"
            ]
        );
        let envs: std::collections::HashMap<_, _> = std
            .get_envs()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|v| v.to_owned())))
            .collect();
        assert_eq!(
            envs["XDG_DATA_HOME"].as_deref(),
            Some(home.join("data").as_os_str())
        );
        assert_eq!(
            envs["XDG_CONFIG_HOME"].as_deref(),
            Some(home.join("config").as_os_str())
        );
        assert_eq!(envs["OPENCODE_AUTH_CONTENT"], None, "removed");
        assert_eq!(
            login_auth_file(home),
            Path::new("/tmp/login-x/data/opencode/auth.json")
        );
    }
}
