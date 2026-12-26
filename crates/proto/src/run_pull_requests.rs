//! A run's own pull request, read and reviewed through Halterio (review
//! F2-2 of the 2026-12-05 security fixes).
//!
//! A Read only or Can edit run has no GitHub login: `gh`'s config is out of
//! reach, `GH_TOKEN` is gone, and a held Codex run is offline. A review
//! posted from one would be a write with the person's token, so that stays
//! closed. Instead the engine, which already runs `gh` for the pull request
//! sweep, answers these tools for the run, limited to the pull requests the
//! engine itself ties to the calling session:
//!
//! - the pull request whose event started the automation run;
//! - pull requests attached to the session, or to a session it started (a
//!   Hive bug's crew). A held session counts only the ones the person
//!   attached: an agent can attach any URL.
//!
//! The listing reads the run's own repository (the automation's project,
//! else the session's checkout). The one write, a review, is open only to a
//! live run of an automation the person made from a review template
//! ([`crate::automations::Automation::pr_review`]) started by a pull
//! request event, on exactly that pull request, once per run.
//!
//! The agent's arguments only choose among these: a pull request outside
//! them is refused, whatever number or URL is asked for.

use serde::{Deserialize, Serialize};

/// The tools' names, as the Halterio MCP server offers them and the
/// built-in automation templates name them.
pub const VIEW_TOOL: &str = "view_pull_request";
pub const DIFF_TOOL: &str = "pull_request_diff";
pub const CHECKS_TOOL: &str = "pull_request_checks";
pub const COMMENTS_TOOL: &str = "pull_request_comments";
pub const LIST_TOOL: &str = "list_repository_pull_requests";
pub const REVIEW_TOOL: &str = "post_pull_request_review";

/// Every tool above.
pub const TOOLS: [&str; 6] = [
    VIEW_TOOL,
    DIFF_TOOL,
    CHECKS_TOOL,
    COMMENTS_TOOL,
    LIST_TOOL,
    REVIEW_TOOL,
];

/// How much of a diff one call returns; the rest by `offset`.
pub const DIFF_PAGE_BYTES: usize = 100 * 1024;
/// How many failing jobs' logs one checks read includes, and how much of
/// each (its end, where the failure is).
pub const FAILED_LOGS: usize = 3;
pub const FAILED_LOG_BYTES: usize = 16 * 1024;
/// A review's limits: its summary, its line comments and each of theirs.
pub const REVIEW_BODY_BYTES: usize = 20_000;
pub const REVIEW_COMMENTS: usize = 30;
pub const REVIEW_COMMENT_BYTES: usize = 4_000;
/// Reviews one automation run may post.
pub const REVIEWS_PER_RUN: u32 = 1;

/// What a tool asks the engine (`PullRequestTool`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PullRequestAction {
    View,
    Diff,
    Checks,
    Comments,
    List,
    Review,
}

impl PullRequestAction {
    /// The action a tool name asks for.
    pub fn of_tool(name: &str) -> Option<Self> {
        Some(match name {
            VIEW_TOOL => Self::View,
            DIFF_TOOL => Self::Diff,
            CHECKS_TOOL => Self::Checks,
            COMMENTS_TOOL => Self::Comments,
            LIST_TOOL => Self::List,
            REVIEW_TOOL => Self::Review,
            _ => return None,
        })
    }
}

/// Which pull requests a listing reads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ListState {
    #[default]
    Open,
    Closed,
    Merged,
    All,
}

/// What a review says overall. There is no approve: a run's review asks
/// for changes or comments, and the person approves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReviewEvent {
    Comment,
    RequestChanges,
}

impl ReviewEvent {
    /// GitHub's name for it.
    pub fn github(self) -> &'static str {
        match self {
            Self::Comment => "COMMENT",
            Self::RequestChanges => "REQUEST_CHANGES",
        }
    }
}

/// One comment on a line of the diff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewLineComment {
    pub path: String,
    /// The line in the file's new version (or the old one, `side: LEFT`).
    pub line: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<String>,
    pub body: String,
}

/// A review to post.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewDraft {
    pub event: ReviewEvent,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub comments: Vec<ReviewLineComment>,
}

impl ReviewDraft {
    /// Why it can't be posted, by [`REVIEW_BODY_BYTES`],
    /// [`REVIEW_COMMENTS`] and [`REVIEW_COMMENT_BYTES`].
    pub fn refusal(&self) -> Option<String> {
        if self.body.trim().is_empty() && self.comments.is_empty() {
            return Some("A review needs a summary or at least one line comment".into());
        }
        if self.body.len() > REVIEW_BODY_BYTES {
            return Some(format!(
                "A review’s summary holds at most {REVIEW_BODY_BYTES} bytes"
            ));
        }
        if self.comments.len() > REVIEW_COMMENTS {
            return Some(format!(
                "A review holds at most {REVIEW_COMMENTS} line comments"
            ));
        }
        for comment in &self.comments {
            if comment.body.trim().is_empty() || comment.body.len() > REVIEW_COMMENT_BYTES {
                return Some(format!(
                    "Each line comment needs 1–{REVIEW_COMMENT_BYTES} bytes"
                ));
            }
            if comment.path.trim().is_empty()
                || comment.path.len() > 1024
                || comment.path.starts_with('/')
                || comment.line == 0
            {
                return Some(
                    "Each line comment needs the file’s path in the repository and a line".into(),
                );
            }
            if comment
                .side
                .as_deref()
                .is_some_and(|side| side != "LEFT" && side != "RIGHT")
            {
                return Some("A line comment’s side is LEFT or RIGHT".into());
            }
        }
        None
    }
}

/// `PullRequestTool`'s parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestToolParams {
    pub action: PullRequestAction,
    /// A number or a github.com URL, chosen among the session's pull
    /// requests. Omitted: the only one there is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_request: Option<String>,
    /// Diff: the byte to start at.
    #[serde(default)]
    pub offset: usize,
    /// Diff: only this file's part.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Checks: include the failing jobs' logs (default yes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logs: Option<bool>,
    /// List.
    #[serde(default)]
    pub state: ListState,
    /// Review.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<ReviewDraft>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(body: &str, comments: usize) -> ReviewDraft {
        ReviewDraft {
            event: ReviewEvent::Comment,
            body: body.into(),
            comments: (0..comments)
                .map(|n| ReviewLineComment {
                    path: "src/lib.rs".into(),
                    line: n as u64 + 1,
                    side: None,
                    body: "here".into(),
                })
                .collect(),
        }
    }

    #[test]
    fn a_review_is_bounded() {
        assert!(draft("Looks off", 0).refusal().is_none());
        assert!(draft("", 1).refusal().is_none());
        assert!(draft(" ", 0).refusal().is_some());
        assert!(
            draft(&"x".repeat(REVIEW_BODY_BYTES + 1), 0)
                .refusal()
                .is_some()
        );
        assert!(draft("x", REVIEW_COMMENTS).refusal().is_none());
        assert!(draft("x", REVIEW_COMMENTS + 1).refusal().is_some());
        let mut long = draft("x", 1);
        long.comments[0].body = "y".repeat(REVIEW_COMMENT_BYTES + 1);
        assert!(long.refusal().is_some());
        let mut absolute = draft("x", 1);
        absolute.comments[0].path = "/etc/passwd".into();
        assert!(absolute.refusal().is_some());
    }

    #[test]
    fn there_is_no_approve() {
        let approve = serde_json::from_value::<ReviewEvent>(serde_json::json!("approve"));
        assert!(approve.is_err());
        assert_eq!(
            serde_json::from_value::<ReviewEvent>(serde_json::json!("requestChanges")).unwrap(),
            ReviewEvent::RequestChanges
        );
    }

    #[test]
    fn every_tool_has_its_action() {
        for tool in TOOLS {
            assert!(PullRequestAction::of_tool(tool).is_some(), "{tool}");
        }
    }
}
