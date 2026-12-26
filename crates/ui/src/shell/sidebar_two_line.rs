//! Two-line session rows (docs/design/ui-simplification.md, P1), a proof of
//! concept behind `simple_ui`.
//!
//! The regular row has three lines: project (with the status word), title,
//! then branch and pull request. The two-line row puts the status on the
//! title line and folds the project into the metadata line:
//!
//! ```text
//! ✳ Design the landing page              ● Needs you
//!   F fieldnotes · ⑂ landing-page               #418
//! ```
//!
//! A branch that is the usual default (`main`, `master`) says nothing the
//! project doesn't, so the row leaves it out.

use super::*;

/// Branch names a two-line row leaves out: the row's project already implies them.
const DEFAULT_BRANCHES: &[&str] = &["main", "master"];

impl Shell {
    /// Whether session rows use the two-line layout. Compact rows win.
    pub(super) fn sidebar_two_line(&self) -> bool {
        self.settings.simple_ui && !self.settings.sidebar_compact
    }

    /// Whether a two-line row names its project on the metadata line. The
    /// Projects sidebar already heads each group with it.
    pub(super) fn sidebar_two_line_project(&self) -> bool {
        self.sidebar_two_line()
            && self.settings.sidebar_show_project_label
            && !self.sidebar_projects_view()
    }

    /// The branch a two-line row shows: none for a default branch.
    pub(super) fn sidebar_two_line_branch<'a>(&self, branch: Option<&'a str>) -> Option<&'a str> {
        branch.filter(|name| !(self.sidebar_two_line() && DEFAULT_BRANCHES.contains(name)))
    }

    /// The height of a sidebar session row under the current settings. Every
    /// list that sizes its rows goes through here, so the two-line layout
    /// can't disagree with the renderer.
    pub(super) fn sidebar_session_row_height(
        &self,
        branch: Option<&str>,
        pull_request: bool,
    ) -> f32 {
        self.sidebar_row_metrics().height(branch, pull_request)
    }

    /// The settings row heights depend on, for a caller that holds a
    /// mutable borrow of the shell while it sizes rows.
    pub(super) fn sidebar_row_metrics(&self) -> SidebarRowMetrics {
        SidebarRowMetrics {
            two_line: self.sidebar_two_line(),
            two_line_project: self.sidebar_two_line_project(),
            compact: self.settings.sidebar_compact,
            show_location: self.sidebar_show_location(),
        }
    }
}

/// `fieldnotes/landing-page` in the fieldnotes project reads `landing-page`:
/// the line names the project just before it. Other prefixes (`feat/`,
/// `claude/`) say something and stay.
pub(super) fn strip_project_prefix(branch: &str, project: &str) -> String {
    let slug: String = project
        .trim()
        .chars()
        .map(|c| {
            if c.is_whitespace() {
                '-'
            } else {
                c.to_ascii_lowercase()
            }
        })
        .collect();
    match branch.split_once('/') {
        Some((prefix, rest)) if !rest.is_empty() && prefix.eq_ignore_ascii_case(&slug) => {
            rest.to_string()
        }
        _ => branch.to_string(),
    }
}

/// See [`Shell::sidebar_row_metrics`].
#[derive(Clone, Copy)]
pub(super) struct SidebarRowMetrics {
    two_line: bool,
    two_line_project: bool,
    compact: bool,
    show_location: bool,
}

impl SidebarRowMetrics {
    pub(super) fn height(self, branch: Option<&str>, pull_request: bool) -> f32 {
        if self.two_line {
            let branch = branch.filter(|name| !DEFAULT_BRANCHES.contains(name));
            sidebar_row_height(
                false,
                false,
                self.two_line_project || branch.is_some(),
                pull_request,
            )
        } else {
            sidebar_row_height(
                self.compact,
                self.show_location,
                branch.is_some(),
                pull_request,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{chat_row_height, sidebar_row_height};
    use super::strip_project_prefix;

    #[test]
    fn the_project_prefix_leaves_the_branch() {
        assert_eq!(
            strip_project_prefix("fieldnotes/landing", "fieldnotes"),
            "landing"
        );
        assert_eq!(
            strip_project_prefix("api-server/retry", "API server"),
            "retry"
        );
        assert_eq!(
            strip_project_prefix("feat/retry", "API server"),
            "feat/retry"
        );
        assert_eq!(
            strip_project_prefix("fieldnotes/", "fieldnotes"),
            "fieldnotes/"
        );
        assert_eq!(strip_project_prefix("main", "fieldnotes"), "main");
    }

    #[test]
    fn two_line_rows_are_one_line_shorter() {
        // Project + title + branch, against title + (project · branch).
        let three = sidebar_row_height(false, true, true, false);
        let two = sidebar_row_height(false, false, true, false);
        assert_eq!(three - two, 16.0);
        assert_eq!(two, chat_row_height(true, false) - 16.0);
    }
}
