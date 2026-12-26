//! The `CLAUDE_CODE_ENTRYPOINT` every Claude process Halterio starts carries:
//! turns, title runs and the slash-command probe. Claude Code sends it with
//! each request (`User-Agent: claude-cli/<v> (external, halterio)` and
//! `cc_entrypoint`), which is how a request says which app made it. Without
//! one the CLI calls itself `sdk-cli`; inherited from a Claude Code session
//! Halterio was launched from, it would say `claude-desktop` (that marker is
//! stripped in `process::owned`).
//!
//! Who wins, last first: Claude's own settings `env` (managed over user), the
//! run's environment, then [`ENTRYPOINT`]. Claude Code reads the entrypoint
//! only from its process environment and ignores the settings one, so
//! Halterio applies that override itself (ported from T3 Code #28410).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::process::Command;

pub(crate) const KEY: &str = "CLAUDE_CODE_ENTRYPOINT";

/// Ours, when nothing more specific names one.
pub(crate) const ENTRYPOINT: &str = "halterio";

/// Set the entrypoint on `cmd`. Call after `apply_run_env`, so a value the
/// run's environment set is the one this keeps or replaces.
pub(crate) fn apply(cmd: &mut Command, run_env: &BTreeMap<String, String>) {
    let settings = settings_paths(&super::config_root(run_env));
    cmd.env(KEY, resolve(run_env, &settings));
}

/// The value for a run with `run_env`, given Claude's settings files in the
/// order the CLI layers them.
fn resolve(run_env: &BTreeMap<String, String>, settings: &[PathBuf]) -> String {
    settings
        .iter()
        .rev()
        .find_map(|path| settings_entrypoint(path))
        .or_else(|| run_env.get(KEY).filter(|v| !v.is_empty()).cloned())
        .unwrap_or_else(|| ENTRYPOINT.to_owned())
}

/// The user's settings, then the administrator's, which win.
fn settings_paths(config_root: &Path) -> Vec<PathBuf> {
    let managed = if cfg!(target_os = "macos") {
        "/Library/Application Support/ClaudeCode/managed-settings.json"
    } else if cfg!(windows) {
        r"C:\Program Files\ClaudeCode\managed-settings.json"
    } else {
        "/etc/claude-code/managed-settings.json"
    };
    vec![config_root.join("settings.json"), PathBuf::from(managed)]
}

/// `env.CLAUDE_CODE_ENTRYPOINT` from one settings file; a missing, unreadable
/// or malformed file names none.
fn settings_entrypoint(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    value
        .get("env")?
        .get(KEY)?
        .as_str()
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn halterio_unless_the_run_or_claudes_settings_name_one() {
        let dir = tempfile::tempdir().unwrap();
        let user = dir.path().join("settings.json");
        let managed = dir.path().join("managed-settings.json");
        let files = [user.clone(), managed.clone()];

        assert_eq!(resolve(&env(&[]), &files), "halterio");
        assert_eq!(resolve(&env(&[(KEY, "")]), &files), "halterio");
        assert_eq!(resolve(&env(&[(KEY, "run")]), &files), "run");

        std::fs::write(&user, r#"{"env":{"CLAUDE_CODE_ENTRYPOINT":"user"}}"#).unwrap();
        assert_eq!(resolve(&env(&[(KEY, "run")]), &files), "user");

        std::fs::write(&managed, r#"{"env":{"CLAUDE_CODE_ENTRYPOINT":"managed"}}"#).unwrap();
        assert_eq!(resolve(&env(&[(KEY, "run")]), &files), "managed");
    }

    #[test]
    fn settings_without_one_or_broken_settings_change_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let user = dir.path().join("settings.json");
        let managed = dir.path().join("managed-settings.json");
        std::fs::write(&user, r#"{"env":{"ANTHROPIC_BASE_URL":"x"}}"#).unwrap();
        std::fs::write(&managed, "{ not json").unwrap();
        assert_eq!(resolve(&env(&[]), &[user, managed]), "halterio");
    }

    #[cfg(unix)]
    #[test]
    fn an_inherited_entrypoint_never_reaches_the_cli() {
        // `owned::configure` strips the launching session's value; ours replaces it.
        let dir = tempfile::tempdir().unwrap();
        let mut cmd = Command::new("claude");
        crate::process::owned::configure(&mut cmd);
        apply(
            &mut cmd,
            &env(&[("CLAUDE_CONFIG_DIR", dir.path().to_str().unwrap())]),
        );
        let set: Vec<_> = cmd
            .as_std()
            .get_envs()
            .filter(|(k, _)| *k == KEY)
            .map(|(_, v)| v.map(|v| v.to_owned()))
            .collect();
        assert_eq!(
            set.last(),
            Some(&Some(std::ffi::OsString::from("halterio")))
        );
    }
}
