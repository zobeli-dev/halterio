//! New project from scratch (T17): `CreateRepo`'s optional GitHub half and
//! `GithubCliStatus`, the check that decides whether the "Create a GitHub
//! repository" box can be ticked.
//!
//! The repository is made with the `gh` CLI on the computer that holds the
//! new folder, as the account `gh` is signed in to there. Private unless the
//! person picks public.

use serde::{Deserialize, Serialize};

use crate::Repo;

/// The account relay refuses `GithubCliStatus` and a `CreateRepo` that asks
/// for a GitHub repository with this text: `gh` acts as that computer's
/// GitHub account, which only that computer or a paired one may use.
pub const GITHUB_OVER_RELAY_REFUSAL: &str =
    "Creating a GitHub repository on another computer needs Direct Link. Pair it in Settings → Devices.";

/// GitHub's own limit on a repository name.
pub const MAX_NAME_CHARS: usize = 100;

/// The folder (and GitHub repository) name for what the person typed, or
/// `None` when nothing usable is left: letters, digits, `.`, `_` and `-`
/// stay, anything else becomes `-`, a leading `-` is dropped (it would read
/// as an option to `gh`), and `.`/`..`-only names are refused, so the name
/// is always one folder inside its parent.
pub fn folder_name(name: &str) -> Option<String> {
    let clean: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let clean = clean.trim_start_matches('-');
    if clean.is_empty()
        || clean.chars().all(|c| c == '-' || c == '.')
        || clean.chars().count() > MAX_NAME_CHARS
    {
        return None;
    }
    Some(clean.to_owned())
}

fn private_by_default() -> bool {
    true
}

/// `CreateRepo`'s `github` param: also create a repository on GitHub and
/// make it the folder's `origin`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewProjectGithub {
    /// Missing means private: public only when asked for.
    #[serde(default = "private_by_default")]
    pub private: bool,
}

impl Default for NewProjectGithub {
    fn default() -> Self {
        Self { private: true }
    }
}

/// What happened on GitHub. The local project exists either way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewProjectGithubOutcome {
    /// `https://github.com/<owner>/<name>` when it was created.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Why it wasn't, in words for people.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `CreateRepo`'s reply: the new repository, plus the GitHub outcome when
/// one was asked for. An older reader takes it as a plain [`Repo`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedRepo {
    #[serde(flatten)]
    pub repo: Repo,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github: Option<NewProjectGithubOutcome>,
}

/// `GithubCliStatus`: can this computer create a GitHub repository?
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum GithubCliStatus {
    /// `gh` is installed and signed in to github.com.
    #[serde(rename_all = "camelCase")]
    Ready {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        login: Option<String>,
    },
    /// `gh` is installed but not signed in.
    SignedOut,
    /// No `gh` on this computer.
    Missing,
}

impl GithubCliStatus {
    /// Why the box is off, or `None` when it can be ticked. `computer` is
    /// where `gh` was checked: "this computer", or the other computer's name.
    pub fn unavailable_reason(&self, computer: &str) -> Option<String> {
        match self {
            GithubCliStatus::Ready { .. } => None,
            GithubCliStatus::SignedOut => Some(format!(
                "Sign in to the GitHub CLI on {computer} first (gh auth login)."
            )),
            GithubCliStatus::Missing => Some(format!(
                "Install the GitHub CLI (gh) on {computer} to create a repository."
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_is_private_unless_public_is_asked_for() {
        let parsed: NewProjectGithub = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(parsed.private);
        let parsed: NewProjectGithub =
            serde_json::from_value(serde_json::json!({ "private": false })).unwrap();
        assert!(!parsed.private);
        assert!(NewProjectGithub::default().private);
    }

    #[test]
    fn a_created_repo_reads_as_a_plain_repo() {
        let created = CreatedRepo {
            repo: Repo {
                path: "/home/me/app".into(),
                name: "app".into(),
                default_branch: Some("main".into()),
            },
            github: Some(NewProjectGithubOutcome {
                url: Some("https://github.com/me/app".into()),
                error: None,
            }),
        };
        let wire = serde_json::to_value(&created).unwrap();
        assert_eq!(wire["path"], "/home/me/app");
        assert_eq!(wire["github"]["url"], "https://github.com/me/app");
        let old: Repo = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(old, created.repo);
        let back: CreatedRepo = serde_json::from_value(wire).unwrap();
        assert_eq!(back, created);
        // A reply without `github` (an older engine) still reads.
        let plain: CreatedRepo = serde_json::from_value(
            serde_json::json!({ "path": "/x", "name": "x", "defaultBranch": null }),
        )
        .unwrap();
        assert_eq!(plain.github, None);
    }

    #[test]
    fn status_wire_shape_and_reasons() {
        let ready = GithubCliStatus::Ready {
            login: Some("octo".into()),
        };
        assert_eq!(
            serde_json::to_value(&ready).unwrap(),
            serde_json::json!({ "state": "ready", "login": "octo" })
        );
        assert_eq!(
            serde_json::to_value(GithubCliStatus::SignedOut).unwrap(),
            serde_json::json!({ "state": "signedOut" })
        );
        assert_eq!(ready.unavailable_reason("studio"), None);
        assert_eq!(
            GithubCliStatus::SignedOut
                .unavailable_reason("studio")
                .as_deref(),
            Some("Sign in to the GitHub CLI on studio first (gh auth login).")
        );
        assert_eq!(
            GithubCliStatus::Missing
                .unavailable_reason("this computer")
                .as_deref(),
            Some("Install the GitHub CLI (gh) on this computer to create a repository.")
        );
    }
}
