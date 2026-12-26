//! Commit, push and open a pull request from the Changes pane (Q9), and the
//! review queue's batch actions (C3). Both send `CommitCheckout`; the message
//! is drafted first with `DraftCommitMessage` and the person may edit it.

use serde::{Deserialize, Serialize};

/// `DraftCommitMessage`: write a commit message for a chat's working tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftCommitMessageRequest {
    /// Empty for a checkout with no chat yet (the new-session canvas's
    /// session card), which then names it by [`Self::cwd`].
    pub chat_id: String,
    pub checkout_id: String,
    /// The checkout's folder on its host, when there is no chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitMessageDraft {
    /// Subject line, then a blank line and a body when the change needs one.
    pub message: String,
    /// The repo's recent subjects follow Conventional Commits, so the draft
    /// does too.
    #[serde(default)]
    pub conventional: bool,
}

/// How far `CommitCheckout` goes after the commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CommitFollowUp {
    #[default]
    Commit,
    Push,
    /// Push, then open a pull request for the branch, or reuse its open one.
    PullRequest,
}

/// `CommitCheckout`: commit every change in a chat's working tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitCheckoutRequest {
    /// Empty for a checkout with no chat yet (the new-session canvas's
    /// session card), which then names it by [`Self::cwd`]; a pull request
    /// opened that way links to no session.
    pub chat_id: String,
    pub checkout_id: String,
    /// The checkout's folder on its host, when there is no chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// The diff checksum the person looked at. A working tree that changed
    /// since is not committed.
    pub expected_checksum: String,
    pub message: String,
    #[serde(default)]
    pub then: CommitFollowUp,
    /// With a push follow-up and a clean working tree, skip the commit and
    /// push what is already committed (the review queue's batch Push, C3).
    /// A dirty tree is still committed with `message` first.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub push_committed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitCheckoutOutcome {
    /// The new commit, or HEAD when `commit_skipped`.
    pub sha: String,
    /// Nothing was committed: the tree was clean and the request asked to
    /// push what was already committed (`push_committed`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub commit_skipped: bool,
    pub branch: Option<String>,
    #[serde(default)]
    pub pushed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_request_url: Option<String>,
    /// The branch already had this open pull request, so none was created.
    #[serde(default)]
    pub pull_request_existed: bool,
    /// What failed after the commit landed ("the push failed: …"), in a
    /// lowercase clause the app completes. The commit stays either way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// How commit messages and pull requests are written (Settings → General →
/// Commit and PR writing), after t3code's source control writing settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WritingStyle {
    /// Match the repo's recent subjects and its AGENTS.md.
    #[default]
    RepoConventions,
    /// Conventional Commits prefixes, concise PR text.
    ConventionalCommits,
    /// The person's own instructions, in every project.
    Custom,
}

impl WritingStyle {
    pub const ALL: [Self; 3] = [
        Self::RepoConventions,
        Self::ConventionalCommits,
        Self::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::RepoConventions => "Repository conventions",
            Self::ConventionalCommits => "Conventional Commits",
            Self::Custom => "Custom instructions",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::RepoConventions => {
                "Matches each repository's recent commit messages and its AGENTS.md."
            }
            Self::ConventionalCommits => {
                "Conventional Commit prefixes, and concise pull request text."
            }
            Self::Custom => "Your instructions, for commits and pull requests in every project.",
        }
    }
}

/// A model for commit messages and pull requests other than the thread
/// naming one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WriterModel {
    pub harness: crate::HarnessId,
    /// None picks the harness's cheapest model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// Per-device writing settings (`GetWritingSettings`, `SetWritingSettings`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WritingSettings {
    pub style: WritingStyle,
    /// Used when `style` is [`WritingStyle::Custom`].
    pub custom_instructions: String,
    /// Fill in the repo's pull request template when it has one.
    pub follow_pull_request_templates: bool,
    /// None writes with the thread naming model.
    pub writer: Option<WriterModel>,
}

impl Default for WritingSettings {
    fn default() -> Self {
        Self {
            style: WritingStyle::default(),
            custom_instructions: String::new(),
            follow_pull_request_templates: true,
            writer: None,
        }
    }
}

/// The longest custom instructions kept, in bytes.
pub const MAX_CUSTOM_INSTRUCTIONS: usize = 20_000;

/// `GetCheckoutUpstream`: how a checkout's branch stands against its remote,
/// for the session card's Pull and Push. With `fetch`, the host fetches the
/// branch's remote first (at most every [`UPSTREAM_FETCH_INTERVAL_SECS`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckoutUpstreamRequest {
    pub cwd: String,
    #[serde(default)]
    pub fetch: bool,
}

/// How often a host fetches for [`CheckoutUpstreamRequest::fetch`] at most,
/// per repository: several windows on one checkout fetch once.
pub const UPSTREAM_FETCH_INTERVAL_SECS: u64 = 30;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckoutUpstream {
    pub checkout_id: String,
    /// The branch HEAD is on; `None` when detached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// What Pull fast-forwards to, e.g. `origin/main`; `None` without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<String>,
    /// Commits on [`Self::upstream`] that HEAD lacks: what Pull brings in.
    #[serde(default)]
    pub behind: u32,
    /// Commits on HEAD that the branch's push target lacks: what Push sends.
    #[serde(default)]
    pub ahead: u32,
    /// Halterio never pushes this branch (`main`, `master`, the remote's
    /// default): Push and Create PR are off.
    #[serde(default)]
    pub push_refused: bool,
    /// Why the fetch failed (offline, signed out); the counts are from the
    /// refs fetched last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetch_error: Option<String>,
}

/// `PullCheckout`: fast-forward a checkout's branch to its upstream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullCheckoutRequest {
    pub cwd: String,
    /// The checkout the person saw: a folder now holding another fails.
    pub checkout_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullCheckoutOutcome {
    pub branch: String,
    pub upstream: String,
    /// HEAD before and after; equal when there was nothing to pull.
    pub from: String,
    pub to: String,
    /// Commits the pull brought in.
    pub commits: u32,
}

impl CommitFollowUp {
    pub fn pushes(self) -> bool {
        matches!(self, Self::Push | Self::PullRequest)
    }
}

/// Branch names Halterio never pushes, whatever the remote calls its default
/// branch. The engine also refuses the push remote's own default (its
/// `HEAD`), which only it can see.
pub fn is_default_branch_name(branch: &str) -> bool {
    matches!(branch.trim(), "main" | "master")
}

/// Whether `subjects` mostly follow Conventional Commits (`type(scope)!: …`).
/// Merge commits and reverts don't count either way.
pub fn uses_conventional_commits<'a>(subjects: impl IntoIterator<Item = &'a str>) -> bool {
    let mut counted = 0usize;
    let mut conventional = 0usize;
    for subject in subjects {
        let subject = subject.trim();
        if subject.is_empty() || subject.starts_with("Merge ") || subject.starts_with("Revert ") {
            continue;
        }
        counted += 1;
        if is_conventional(subject) {
            conventional += 1;
        }
    }
    counted >= 3 && conventional * 2 > counted
}

fn is_conventional(subject: &str) -> bool {
    let Some((head, rest)) = subject.split_once(':') else {
        return false;
    };
    if !rest.starts_with(' ') {
        return false;
    }
    let head = head.strip_suffix('!').unwrap_or(head);
    let kind = match head.split_once('(') {
        Some((kind, scope)) => {
            let Some(scope) = scope.strip_suffix(')') else {
                return false;
            };
            if scope.is_empty() || scope.contains(['(', ')', ' ']) {
                return false;
            }
            kind
        }
        None => head,
    };
    !kind.is_empty() && kind.len() <= 12 && kind.bytes().all(|b| b.is_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conventional_history_is_recognised() {
        let subjects = [
            "feat(ui): add the commit button",
            "fix: keep the draft",
            "Merge pull request #1 from x/y",
            "docs(orchestration)!: rename a field",
            "Update README",
        ];
        assert!(uses_conventional_commits(subjects));
    }

    #[test]
    fn plain_history_is_not() {
        let subjects = [
            "Add the commit button",
            "Fix: keep the draft",
            "wip: try",
            "Tidy up",
        ];
        assert!(!uses_conventional_commits(subjects));
        assert!(!uses_conventional_commits(["feat: one", "fix: two"]));
        assert!(!is_conventional("feat(ui):no space"));
        assert!(!is_conventional("feat(): empty scope"));
        assert!(is_conventional("chore(ci)!: drop macOS"));
    }

    #[test]
    fn writing_settings_default_to_repo_conventions_with_templates() {
        let empty: WritingSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(empty, WritingSettings::default());
        assert!(empty.follow_pull_request_templates);
        assert_eq!(empty.style, WritingStyle::RepoConventions);
        let custom: WritingSettings = serde_json::from_value(serde_json::json!({
            "style": "custom", "customInstructions": "Short subjects.",
            "writer": { "harness": "claude-code", "model": "claude-haiku-4-5" },
        }))
        .unwrap();
        assert_eq!(custom.style, WritingStyle::Custom);
        assert!(custom.follow_pull_request_templates);
        assert_eq!(
            serde_json::to_value(WritingStyle::ConventionalCommits).unwrap(),
            "conventionalCommits"
        );
    }

    #[test]
    fn follow_up_defaults_to_commit_and_round_trips() {
        let request: CommitCheckoutRequest = serde_json::from_str(
            r#"{"chatId":"c","checkoutId":"k","expectedChecksum":"s","message":"m"}"#,
        )
        .unwrap();
        assert_eq!(request.then, CommitFollowUp::Commit);
        assert!(!request.push_committed);
        // Hosts from before C3 never see the new field unless it is set.
        assert!(
            !serde_json::to_string(&request)
                .unwrap()
                .contains("pushCommitted")
        );
        assert!(is_default_branch_name("main") && is_default_branch_name("master"));
        assert!(!is_default_branch_name("halterio/main-fix"));
        assert_eq!(
            serde_json::to_string(&CommitFollowUp::PullRequest).unwrap(),
            "\"pullRequest\""
        );
        assert!(CommitFollowUp::Push.pushes() && !CommitFollowUp::Commit.pushes());
    }
}
