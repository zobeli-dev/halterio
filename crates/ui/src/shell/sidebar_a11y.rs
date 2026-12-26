//! Accessible names for the sidebar (sidebar-redesign §6 S9): what a screen
//! reader announces for a thread row, and the expanded state of every
//! section header.

use super::*;

/// One sentence for a thread row: what the eye takes in across its three
/// lines. "Fix auth, web-app, Needs you, branch fix/token, pull request 219".
/// A row wearing the draft marker (DAN-105) ends "…, has unsent draft".
pub(super) fn sidebar_row_label(
    title: &str,
    project: &str,
    status: Option<&str>,
    branch: Option<&str>,
    pull_request: Option<u64>,
    unsent_draft: bool,
) -> String {
    let mut parts = vec![title.to_string()];
    if !project.is_empty() {
        parts.push(project.to_string());
    }
    parts.extend(status.map(str::to_string));
    parts.extend(branch.map(|branch| format!("branch {branch}")));
    parts.extend(pull_request.map(|number| format!("pull request {number}")));
    if unsent_draft {
        parts.push(super::draft_marker::UNSENT_DRAFT_A11Y.to_string());
    }
    parts.join(", ")
}

/// A section header is a disclosure button: its label, and whether its
/// body shows.
/// It is a tab stop too: Enter or Space toggles it (GPUI clicks a focused
/// element on either), with an inset ring while it has keyboard focus (paint
/// only, and inside the row so the sidebar's scroll clip never cuts it).
pub(super) fn disclosure_a11y(
    theme: &Theme,
    header: gpui::Stateful<gpui::Div>,
    label: impl Into<SharedString>,
    open: bool,
) -> gpui::Stateful<gpui::Div> {
    let ring = theme.accent;
    header
        .role(gpui::Role::Button)
        .aria_label(label)
        .aria_expanded(open)
        .tab_index(0)
        .rounded(px(6.0))
        .focus_visible(move |style| {
            style.shadow(vec![gpui::BoxShadow {
                color: ring,
                offset: gpui::point(px(0.0), px(0.0)),
                blur_radius: px(0.0),
                spread_radius: px(2.0),
                inset: true,
            }])
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_reads_as_one_sentence() {
        assert_eq!(
            sidebar_row_label(
                "Fix auth",
                "web-app",
                Some("Needs you"),
                Some("fix/token"),
                Some(219),
                false
            ),
            "Fix auth, web-app, Needs you, branch fix/token, pull request 219"
        );
        assert_eq!(
            sidebar_row_label("Idle", "", None, None, None, false),
            "Idle"
        );
        assert_eq!(
            sidebar_row_label("Fix auth", "web-app", Some("Done"), None, None, true),
            "Fix auth, web-app, Done, has unsent draft"
        );
    }
}
