//! Pi's own sign-in for Settings → Accounts (docs/design/agent-sign-in.md
//! §3.3). Pi's `/login` lives in its TUI; the same provider logins ship,
//! headless, as the `pi-ai login <provider>` tool inside Pi's own package
//! (`@earendil-works/pi-ai`, formerly `@mariozechner/pi-ai`). It prints the
//! sign-in page or device code, reads answers and a pasted redirect from
//! stdin, and writes `auth.json` in its working directory, in the same
//! per-provider shape as Pi's agent dir. Halterio runs that tool from the
//! user's Pi install, with the working directory set to a throwaway agent
//! dir, so Pi signs itself in and Halterio is never the OAuth client.

use std::path::{Path, PathBuf};

use crate::HarnessError;
use crate::process::Command;

/// The npm scopes Pi's packages have been published under, newest first.
const SCOPES: &[&str] = &["@earendil-works", "@mariozechner"];

/// Pi's `pi-ai login <provider>`, run in `agent_dir` ([`apply_login_args`]).
pub fn login_command(agent_dir: &Path, provider: &str) -> Result<Command, HarnessError> {
    let pi = super::PiHarness::new().resolve_executable()?;
    let entry = login_entry(&pi).ok_or_else(|| {
        HarnessError::NotInstalled(format!(
            "this Pi install ({}) doesn't include its sign-in tool (pi-ai); update Pi with \
             npm, or run /login in Pi on this device",
            pi.display()
        ))
    })?;
    let (program, args) = crate::adapter_install::launch_for_entry(&entry)?;
    let mut cmd = Command::new(&program);
    crate::compose_child_path(&mut cmd, &program);
    cmd.args(args);
    apply_login_args(&mut cmd, agent_dir, provider);
    Ok(cmd)
}

/// The arguments and environment of [`login_command`], for a command whose
/// binary the caller chose (tests point it at a stand-in CLI).
pub fn apply_login_args(cmd: &mut Command, agent_dir: &Path, provider: &str) {
    cmd.args(["login", provider])
        .current_dir(agent_dir)
        .env("PI_CODING_AGENT_DIR", agent_dir);
}

/// The `pi-ai` login tool that ships with the Pi at `pi` (an npm install's
/// bin link or Windows shim), if this install has one. A standalone binary
/// has none.
pub fn login_entry(pi: &Path) -> Option<PathBuf> {
    let real = std::fs::canonicalize(pi).unwrap_or_else(|_| pi.to_path_buf());
    login_entry_candidates(&real)
        .into_iter()
        .chain(login_entry_candidates(pi))
        .find(|candidate| candidate.is_file())
}

/// Where `pi-ai`'s `dist/cli.js` can sit relative to Pi's executable: nested
/// in Pi's package or hoisted next to it, from the package's own bin
/// (`…/pi-coding-agent/dist/cli.js`), a Unix prefix bin
/// (`<prefix>/bin/pi` → `<prefix>/lib/node_modules`) or a Windows shim
/// (`%APPDATA%\npm\pi.cmd` → `npm\node_modules`). Pure.
fn login_entry_candidates(pi: &Path) -> Vec<PathBuf> {
    let tool =
        |root: &Path, scope: &str| root.join(scope).join("pi-ai").join("dist").join("cli.js");
    let mut out = Vec::new();
    for dir in pi.ancestors().skip(1).take(6) {
        for scope in SCOPES {
            let modules = dir.join("node_modules");
            out.push(tool(&modules, scope));
            if dir.file_name().is_some_and(|name| name == "node_modules") {
                out.push(tool(dir, scope));
            }
            for package_root in [modules.clone(), dir.join("lib").join("node_modules")] {
                for pi_scope in SCOPES {
                    out.push(tool(
                        &package_root
                            .join(pi_scope)
                            .join("pi-coding-agent")
                            .join("node_modules"),
                        scope,
                    ));
                }
                out.push(tool(&package_root, scope));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
    }

    #[test]
    fn the_login_tool_is_found_in_each_npm_layout() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        // The package's own bin, the tool nested in the package.
        let package = root.join("a/lib/node_modules/@earendil-works/pi-coding-agent");
        let nested = package.join("node_modules/@earendil-works/pi-ai/dist/cli.js");
        touch(&nested);
        touch(&package.join("dist/cli.js"));
        assert_eq!(
            login_entry(&package.join("dist/cli.js")),
            Some(nested.clone())
        );
        // A prefix bin that isn't a link (a copied shim).
        touch(&root.join("a/bin/pi"));
        assert_eq!(login_entry(&root.join("a/bin/pi")), Some(nested));
        // Hoisted next to Pi, under the old scope.
        let old = root.join("b/lib/node_modules/@mariozechner");
        let hoisted = old.join("pi-ai/dist/cli.js");
        touch(&hoisted);
        touch(&old.join("pi-coding-agent/dist/cli.js"));
        assert_eq!(
            login_entry(&old.join("pi-coding-agent/dist/cli.js")),
            Some(hoisted)
        );
        // A Windows shim beside node_modules.
        let shim_dir = root.join("c/npm");
        let windows = shim_dir.join(
            "node_modules/@earendil-works/pi-coding-agent/node_modules/@earendil-works/pi-ai/dist/cli.js",
        );
        touch(&windows);
        touch(&shim_dir.join("pi.cmd"));
        assert_eq!(login_entry(&shim_dir.join("pi.cmd")), Some(windows));
        // A standalone binary has no tool.
        touch(&root.join("d/bin/pi"));
        assert_eq!(login_entry(&root.join("d/bin/pi")), None);
    }

    #[test]
    fn the_login_writes_into_the_throwaway_agent_dir() {
        let dir = Path::new("/tmp/login-y/agent");
        let mut cmd = Command::new("pi-ai");
        apply_login_args(&mut cmd, dir, "openai-codex");
        let std = cmd.as_std_mut();
        let args: Vec<_> = std
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args, ["login", "openai-codex"]);
        assert_eq!(std.get_current_dir(), Some(dir));
    }
}
