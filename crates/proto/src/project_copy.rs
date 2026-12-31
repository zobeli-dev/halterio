//! Copy a project to another computer (Phase 10 T14): clone its origin there
//! on the branch it is on, and optionally the ignored files its
//! `.worktreeinclude` names (such as `.env`).
//!
//! The ignored files are secrets more often than not, so they travel only
//! over Direct Link (Noise, end to end), never through the account relay,
//! whose frames the edge can read. They are off by default, listed before
//! anything is copied, and capped per file and in total.

use serde::{Deserialize, Serialize};

use crate::Repo;
use crate::worktree_env::{IncludeSkip, IncludeSkipReason};

/// The largest ignored file that is copied.
pub const MAX_COPY_FILE_BYTES: u64 = 1024 * 1024;
/// At most this many ignored files are copied.
pub const MAX_COPY_FILES: usize = 100;
/// The ignored files copied add up to at most this.
pub const MAX_COPY_TOTAL_BYTES: u64 = 10 * 1024 * 1024;

/// Why ignored files can't come along to a computer the account relay
/// reaches. One line, for the dialog and for the engine's refusal.
pub const DIRECT_LINK_ONLY: &str = "Ignored files are copied only over Direct Link, which is \
     encrypted end to end. Pair with that computer in Settings → Remote access.";

/// Why a project whose origin only its own computer can use isn't copied.
pub const NOT_COPYABLE_ORIGIN: &str = "This project’s origin is a folder or an address only its \
     own computer can use. Push it to a Git server, make that its origin, then try again.";

/// Whether `url` names a repository on a Git server: `https`, `http`, `ssh`,
/// `git` or scp-style `user@host:path`. A folder, a network share, `file://`
/// and a helper program's address (`helper::…`) don't. Another computer's
/// address is cloned only when it is one of these.
pub fn is_network_address(url: &str) -> bool {
    let url = url.trim();
    if url.contains('\\') {
        return false;
    }
    if let Some((scheme, rest)) = url.split_once("://") {
        let known = ["https", "http", "ssh", "git", "git+ssh", "ssh+git"];
        let known = known.iter().any(|name| name.eq_ignore_ascii_case(scheme));
        return known && !rest.is_empty();
    }
    // scp style: a host, then `:` before any `/`. An IPv6 host is in brackets.
    let after_user = match url.find(['@', ':', '/']) {
        Some(at) if url[at..].starts_with('@') => at + 1,
        _ => 0,
    };
    let host_end = if url[after_user..].starts_with('[') {
        url.find("]:").map(|end| end + 1)
    } else {
        url.find(':')
    };
    let Some(host_end) = host_end else {
        return false;
    };
    let (host, path) = (&url[..host_end], &url[host_end + 1..]);
    let drive = host.len() == 1 && host.as_bytes()[0].is_ascii_alphabetic();
    host.len() > after_user
        && !host.contains('/')
        && !drive
        && !path.is_empty()
        && !path.starts_with(':')
}

/// What the source computer says about copying a project
/// (`GetProjectCopyPlan`). Names and sizes only, never contents.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProjectCopyPlan {
    /// The `origin` remote's URL; `None` when the project has none.
    pub origin_url: Option<String>,
    /// The branch checked out; `None` on a detached HEAD.
    pub branch: Option<String>,
    /// Whether `origin/<branch>` exists in the project's remote-tracking refs.
    pub branch_on_origin: bool,
    /// Commits on HEAD that no `origin/*` ref has (as of the last fetch).
    pub unpushed: u32,
    /// Changes to tracked files that a clone wouldn't carry.
    pub uncommitted: bool,
    /// The project has a `.worktreeinclude`.
    pub has_include: bool,
    /// The files `.worktreeinclude` names that Git doesn't track, sorted;
    /// `skip` says why one won't be copied.
    pub files: Vec<ProjectCopyFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCopyFile {
    pub path: String,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip: Option<IncludeSkipReason>,
}

impl ProjectCopyPlan {
    /// Why the project can't be copied as it is, for the person: no origin
    /// another computer can clone from, or work that a clone would leave
    /// behind.
    pub fn blocker(&self) -> Option<String> {
        let origin = self.origin_url.as_deref().unwrap_or_default();
        if origin.trim().is_empty() {
            return Some("This project has no origin remote to clone from.".into());
        }
        if !is_network_address(origin) {
            return Some(NOT_COPYABLE_ORIGIN.into());
        }
        let Some(branch) = self.branch.as_deref() else {
            // A detached HEAD: the copy clones the default branch, so any
            // commit no origin branch holds would be left behind.
            return (self.unpushed > 0).then(|| {
                "Check out a branch and push it first: this project is on a commit \
                 that isn’t on origin."
                    .to_string()
            });
        };
        if self.unpushed > 0 {
            let commits = if self.unpushed == 1 {
                "1 commit isn’t".to_string()
            } else {
                format!("{} commits aren’t", self.unpushed)
            };
            return Some(format!("Push {branch} first: {commits} on origin yet."));
        }
        if !self.branch_on_origin {
            return Some(format!("Push {branch} first: it isn’t on origin yet."));
        }
        None
    }

    /// The ignored files that would be copied.
    pub fn copyable(&self) -> impl Iterator<Item = &ProjectCopyFile> {
        self.files.iter().filter(|file| file.skip.is_none())
    }
}

/// `CopyProject`'s answer: the clone on the target computer and what
/// happened to each ignored file asked for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCopyResult {
    pub repo: Repo,
    #[serde(default)]
    pub copied: Vec<String>,
    #[serde(default)]
    pub skipped: Vec<IncludeSkip>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> ProjectCopyPlan {
        ProjectCopyPlan {
            origin_url: Some("git@github.com:acme/app.git".into()),
            branch: Some("main".into()),
            branch_on_origin: true,
            ..Default::default()
        }
    }

    #[test]
    fn a_pushed_branch_with_an_origin_can_be_copied() {
        assert_eq!(plan().blocker(), None);
        // A detached HEAD whose commit is on origin clones the default branch.
        let detached = ProjectCopyPlan {
            branch: None,
            branch_on_origin: false,
            ..plan()
        };
        assert_eq!(detached.blocker(), None);
        // A detached HEAD with commits no origin branch has: refused.
        let detached_ahead = ProjectCopyPlan {
            unpushed: 2,
            ..detached
        };
        assert!(
            detached_ahead.blocker().unwrap().contains("isn’t on origin"),
            "{detached_ahead:?}"
        );
    }

    #[test]
    fn only_addresses_on_a_git_server_are_network_ones() {
        for url in [
            "https://github.com/acme/app.git",
            "http://git.example.com/app",
            "ssh://git@git.example.com:2222/acme/app.git",
            "git://git.example.com/app.git",
            "git+ssh://git@git.example.com/app.git",
            "git@github.com:acme/app.git",
            "github-work:acme/app.git",
            "git.example.com:teams/a@b/app.git",
            "git.example.com:/srv/app.git",
            "git@[::1]:acme/app.git",
            "[::1]:acme/app.git",
            " https://github.com/acme/app.git ",
            "HTTPS://github.com/acme/app.git",
            "Ssh://git@git.example.com/app.git",
        ] {
            assert!(is_network_address(url), "{url}");
        }
        for url in [
            "",
            "app",
            "/srv/app.git",
            "../app",
            "./a:b",
            "/srv/a@b:c",
            "file:///srv/app.git",
            "FILE:///srv/app.git",
            "ftp://git.example.com/app.git",
            "https://",
            "C:\\code\\app",
            "C:/code/app",
            "\\\\host\\share\\app",
            "//host/share/app",
            "git@host:a\\b",
            "helper::app",
            "helper::https://git.example.com/app",
            "user@helper::app",
            ":app",
            "git@:app",
            "host:",
            "[::1]",
        ] {
            assert!(!is_network_address(url), "{url}");
        }
    }

    #[test]
    fn an_origin_only_its_own_computer_can_use_blocks_the_copy() {
        for url in ["/srv/app.git", "file:///srv/app.git", "helper::app"] {
            let local = ProjectCopyPlan {
                origin_url: Some(url.into()),
                ..plan()
            };
            assert_eq!(local.blocker().as_deref(), Some(NOT_COPYABLE_ORIGIN));
        }
    }

    #[test]
    fn no_origin_or_unpushed_work_blocks_the_copy() {
        let none = ProjectCopyPlan {
            origin_url: None,
            ..plan()
        };
        assert!(none.blocker().unwrap().contains("no origin"));
        let ahead = ProjectCopyPlan {
            unpushed: 3,
            ..plan()
        };
        assert_eq!(
            ahead.blocker().unwrap(),
            "Push main first: 3 commits aren’t on origin yet."
        );
        let one = ProjectCopyPlan {
            unpushed: 1,
            ..plan()
        };
        assert!(one.blocker().unwrap().contains("1 commit isn’t"));
        let local_branch = ProjectCopyPlan {
            branch: Some("wip".into()),
            branch_on_origin: false,
            ..plan()
        };
        assert_eq!(
            local_branch.blocker().unwrap(),
            "Push wip first: it isn’t on origin yet."
        );
    }

    #[test]
    fn skipped_files_are_listed_but_not_copied() {
        let plan = ProjectCopyPlan {
            files: vec![
                ProjectCopyFile {
                    path: ".env".into(),
                    bytes: 12,
                    skip: None,
                },
                ProjectCopyFile {
                    path: "big.sqlite".into(),
                    bytes: 5 << 20,
                    skip: Some(IncludeSkipReason::TooLarge),
                },
            ],
            ..plan()
        };
        let names: Vec<_> = plan.copyable().map(|file| file.path.as_str()).collect();
        assert_eq!(names, [".env"]);
    }
}
