//! What git may use for an address from another computer: network protocols
//! only, and of those the ones the person's own git would use.
//!
//! `GIT_ALLOW_PROTOCOL` replaces every `protocol.*` setting, so the stricter
//! ones are read first and leave the list.

use std::path::Path;

use super::Repos;
use crate::EngineError;

/// Halterio's limit, whatever the person's git takes.
#[cfg(not(test))]
const PROTOCOLS: &[&str] = &["http", "https", "git", "ssh"];
/// The origins of the tests in this crate are folders.
#[cfg(test)]
const PROTOCOLS: &[&str] = &["http", "https", "git", "ssh", "file"];

/// `url` with its scheme in lower case, as git's list has it.
pub(super) fn lower_scheme(url: &str) -> String {
    match url.split_once("://") {
        Some((scheme, rest)) => format!("{}://{rest}", scheme.to_ascii_lowercase()),
        None => url.to_owned(),
    }
}

/// `GIT_ALLOW_PROTOCOL` for a clone into a new folder of `parent`.
pub(super) async fn protocols(parent: &Path) -> Result<String, EngineError> {
    // As in git: the variable, when there is one, goes before the settings.
    if let Some(inherited) = std::env::var_os("GIT_ALLOW_PROTOCOL") {
        let inherited = inherited.to_string_lossy();
        return Ok(list(|name| inherited.split(':').any(|taken| taken == name)));
    }
    // A setting can be for the repositories in one folder (`includeIf`), so
    // it is asked in an empty one beside the clone.
    let beside = tempfile::Builder::new()
        .prefix(".halterio-clone-")
        .tempdir_in(parent)?;
    let init = ["init", "--quiet"];
    Repos::printed(Repos::git_command(&init, Some(beside.path())), &init, None).await?;
    let read = [
        "config",
        "--null",
        "--get-regexp",
        r"^protocol\.(.*\.)?allow$",
    ];
    let output = Repos::git_command(&read, Some(beside.path()))
        .output()
        .await?;
    // 1: there are none.
    if !output.status.success() && output.status.code() != Some(1) {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let message = Repos::failure_message(&read, output.status, &stderr);
        return Err(EngineError::Other(message));
    }
    let settings = String::from_utf8_lossy(&output.stdout);
    let from_user = std::env::var("GIT_PROTOCOL_FROM_USER").ok();
    Ok(list(|name| takes(&settings, from_user.as_deref(), name)))
}

fn list(takes: impl Fn(&str) -> bool) -> String {
    let mut names = PROTOCOLS.to_vec();
    names.retain(|name| takes(name));
    if names.is_empty() {
        // An empty variable may count as none at all on Windows.
        return "none".into();
    }
    names.join(":")
}

/// Whether git takes `name` with these settings (`git config --null`): the
/// last of its own, else the last for all. A value git doesn't know, or
/// none, is a no.
fn takes(settings: &str, from_user: Option<&str>, name: &str) -> bool {
    let last = |key: &str| {
        let entries = settings.split_terminator('\0');
        let mut values = entries.map(|entry| entry.split_once('\n').unwrap_or((entry, "")));
        values.rfind(|(found, _)| *found == key)
    };
    let setting = last(&format!("protocol.{name}.allow")).or_else(|| last("protocol.allow"));
    match setting
        .map(|(_, value)| value.to_ascii_lowercase())
        .as_deref()
    {
        None | Some("always") => true,
        Some("user") => !from_user.is_some_and(|value| {
            let value = value.to_ascii_lowercase();
            ["", "0", "false", "no", "off"].contains(&value.as_str())
        }),
        Some(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn left(settings: &str) -> String {
        list(|name| name != "file" && takes(settings, None, name))
    }

    #[test]
    fn a_stricter_setting_leaves_the_list_and_none_adds_to_it() {
        for (settings, expected) in [
            ("", "http:https:git:ssh"),
            ("protocol.http.allow\nnever\0", "https:git:ssh"),
            ("protocol.http.allow\nNEVER\0", "https:git:ssh"),
            (
                "protocol.allow\nnever\0protocol.https.allow\nalways\0",
                "https",
            ),
            (
                "protocol.https.allow\nuser\0protocol.allow\nnever\0",
                "https",
            ),
            (
                "protocol.git.allow\nnever\0protocol.git.allow\nalways\0",
                "http:https:git:ssh",
            ),
            (
                "protocol.git.allow\nalways\0protocol.git.allow\nnever\0",
                "http:https:ssh",
            ),
            ("protocol.ext.allow\nalways\0", "http:https:git:ssh"),
            ("protocol.ssh.allow\0", "http:https:git"),
            ("protocol.ssh.allow\nsometimes\0", "http:https:git"),
            ("protocol.allow\nnever\0", "none"),
        ] {
            assert_eq!(left(settings), expected, "{settings:?}");
        }
    }

    #[test]
    fn a_setting_for_the_persons_own_addresses_follows_gits_variable() {
        let settings = "protocol.http.allow\nuser\0";
        assert!(takes(settings, None, "http"));
        assert!(takes(settings, Some("1"), "http"));
        assert!(!takes(settings, Some("0"), "http"));
        assert!(takes(settings, Some("0"), "https"));
    }

    #[test]
    fn only_the_scheme_is_put_in_lower_case() {
        let lower = lower_scheme("HttpS://Git.example.com/Team/App");
        assert_eq!(lower, "https://Git.example.com/Team/App");
        assert_eq!(lower_scheme("Work:Team/App"), "Work:Team/App");
    }
}
