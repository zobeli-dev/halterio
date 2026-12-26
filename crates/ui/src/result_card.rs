//! The transcript's card for a side chat's `report_result` (Phase 7, O5;
//! `docs/design/agent-orchestration.md` §4): the status the agent reported,
//! its summary, and where the work is (branch, pull request, files, notes).
//! The parent agent reads the same result from the MCP tools; this is what
//! the person sees when they open the side chat.

use std::sync::Arc;

use gpui::{AnyElement, FontWeight, Hsla, SharedString, div, prelude::*, px};
use halterio_doc::{ResultArtifacts, ResultStatus};

use crate::theme::Theme;

/// Paths the card lists before "and N more".
const FILES_SHOWN: usize = 6;

/// One `result` part, ready to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct ResultCard {
    pub status: ResultStatus,
    pub summary: SharedString,
    pub branch: Option<SharedString>,
    pub pr_url: Option<SharedString>,
    pub files: Arc<Vec<SharedString>>,
    pub notes: Option<SharedString>,
}

impl ResultCard {
    pub fn new(status: ResultStatus, summary: &str, artifacts: &ResultArtifacts) -> Self {
        Self {
            status,
            summary: summary.trim().to_owned().into(),
            branch: artifacts.branch.clone().map(Into::into),
            pr_url: artifacts.pr_url.clone().map(Into::into),
            files: Arc::new(artifacts.files.iter().cloned().map(Into::into).collect()),
            notes: artifacts.notes.clone().map(Into::into),
        }
    }

    /// The label after "Result ·".
    pub fn status_label(&self) -> &'static str {
        match self.status {
            ResultStatus::Done => "Done",
            ResultStatus::Blocked => "Blocked",
            ResultStatus::Failed => "Failed",
        }
    }

    /// What Copy puts on the clipboard: the card as plain text.
    pub fn copy_text(&self) -> String {
        let mut text = format!("Result: {}\n\n{}", self.status_label(), self.summary);
        if let Some(branch) = &self.branch {
            text.push_str(&format!("\nBranch: {branch}"));
        }
        if let Some(url) = &self.pr_url {
            text.push_str(&format!("\nPull request: {url}"));
        }
        if !self.files.is_empty() {
            text.push_str("\nFiles:");
            for file in self.files.iter() {
                text.push_str(&format!("\n  {file}"));
            }
        }
        if let Some(notes) = &self.notes {
            text.push_str(&format!("\nNotes: {notes}"));
        }
        text
    }

    fn tones(&self, theme: &Theme) -> (Hsla, Hsla, &'static str) {
        match self.status {
            ResultStatus::Done => (theme.success, theme.success_muted, crate::icons::CHECK),
            ResultStatus::Blocked => (
                theme.warning,
                theme.warning_muted,
                crate::icons::DANGER_TRIANGLE,
            ),
            ResultStatus::Failed => (theme.danger, theme.danger_muted, crate::icons::CLOSE_CIRCLE),
        }
    }
}

/// The card: a status-tinted wash with a header tile, the summary, then one
/// line per artifact. Text wraps; nothing widens a narrow side-chat pane.
pub fn result_card(card: &ResultCard, theme: &Theme) -> AnyElement {
    let (accent, muted, icon) = card.tones(theme);
    let header = div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .flex_none()
                .size(px(20.0))
                .rounded(px(6.0))
                .bg(accent.opacity(0.14))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    crate::icons::icon(icon)
                        .size(px(12.0))
                        .text_color(muted.opacity(0.9)),
                ),
        )
        .child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .text_color(muted.opacity(0.9))
                .child(format!("Result · {}", card.status_label())),
        )
        .child(div().flex_1())
        .child(copy_button(card.copy_text(), accent, muted));

    let line = |icon: &'static str, body: AnyElement| {
        div()
            .w_full()
            .min_w_0()
            .flex()
            .items_start()
            .gap(px(8.0))
            .child(
                div().flex_none().pt(px(4.0)).child(
                    crate::icons::icon(icon)
                        .size(px(12.0))
                        .text_color(theme.text_muted.opacity(0.8)),
                ),
            )
            .child(div().flex_1().min_w_0().child(body))
    };
    let mono = |text: SharedString| {
        div()
            .min_w_0()
            .font_family(theme.font_mono.clone())
            .text_color(theme.text_muted)
            .child(text)
            .into_any_element()
    };

    let mut details: Vec<AnyElement> = Vec::new();
    if let Some(branch) = &card.branch {
        details.push(line(crate::icons::GIT_BRANCH, mono(branch.clone())).into_any_element());
    }
    if let Some(url) = &card.pr_url {
        let target = url.to_string();
        let link = match pull_request_number(url) {
            // The "#482" chip pull requests get elsewhere; the address is in
            // its tooltip and a click still opens it.
            Some(number) => {
                let wash = theme.text_muted;
                div()
                    .id("result-pr")
                    .debug_selector(|| "result-pr".into())
                    .h(px(20.0))
                    .px(px(7.0))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .bg(wash.opacity(0.10))
                    .hover(move |s| s.bg(wash.opacity(0.18)))
                    .font_family(theme.font_mono.clone())
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(11.0))
                    .text_color(theme.text)
                    .cursor_pointer()
                    .role(gpui::Role::Link)
                    .aria_label(format!("Open pull request {number}"))
                    .tooltip(crate::settings::widgets::text_tooltip(url.clone()))
                    .on_click(move |_, _, cx| cx.open_url(&target))
                    .child(format!("#{number}"))
            }
            None => div()
                .id("result-pr")
                .min_w_0()
                .text_color(theme.accent)
                .cursor_pointer()
                .hover(|s| s.underline())
                .on_click(move |_, _, cx| cx.open_url(&target))
                .child(url.clone()),
        };
        // The chip is shorter than a text line: keep it level with the icon.
        let link = div().flex().child(link).into_any_element();
        details.push(line(crate::icons::PULL_REQUEST, link).into_any_element());
    }
    if !card.files.is_empty() {
        let mut list = div().min_w_0().flex().flex_col().gap(px(2.0));
        for file in card.files.iter().take(FILES_SHOWN) {
            list = list.child(mono(file.clone()));
        }
        let more = card.files.len().saturating_sub(FILES_SHOWN);
        if more > 0 {
            list = list.child(
                div()
                    .text_color(theme.text_faint)
                    .child(format!("and {more} more")),
            );
        }
        details.push(line(crate::icons::DOCUMENT, list.into_any_element()).into_any_element());
    }
    if let Some(notes) = &card.notes {
        let body = div()
            .min_w_0()
            .text_color(theme.text_muted)
            .child(notes.clone())
            .into_any_element();
        details.push(line(crate::icons::INFO_CIRCLE, body).into_any_element());
    }

    div()
        .py(px(6.0))
        .w_full()
        .min_w_0()
        .child(
            div()
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(accent.opacity(0.18))
                .bg(accent.opacity(0.06))
                .px(px(12.0))
                .py(px(10.0))
                .text_size(px(12.0))
                .child(header)
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_size(crate::typography::ui_rems(13.0))
                        .text_color(theme.text)
                        .child(card.summary.clone()),
                )
                .when(!details.is_empty(), |el| {
                    el.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .pt(px(2.0))
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .children(details),
                    )
                }),
        )
        .into_any_element()
}

/// The number in a pull or merge request address (GitHub `/pull/482`,
/// GitLab `/-/merge_requests/482`, Bitbucket `/pull-requests/482`), if it
/// is one.
fn pull_request_number(url: &str) -> Option<u64> {
    let path = url.split(['?', '#']).next()?.trim_end_matches('/');
    let mut segments = path.rsplit('/');
    let number = segments.next()?.parse().ok()?;
    matches!(
        segments.next()?,
        "pull" | "pulls" | "merge_requests" | "pull-requests"
    )
    .then_some(number)
}

fn copy_button(text: String, accent: Hsla, muted: Hsla) -> impl IntoElement {
    div()
        .id("result-copy")
        .flex_none()
        .size(px(20.0))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(accent.opacity(0.12)))
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
        })
        .tooltip(crate::settings::widgets::text_tooltip("Copy result"))
        .child(
            crate::icons::icon(crate::icons::COPY)
                .size(px(12.0))
                .text_color(muted.opacity(0.8)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_text_lists_everything() {
        let card = ResultCard::new(
            ResultStatus::Blocked,
            " Needs a name. ",
            &ResultArtifacts {
                branch: Some("halterio/a".into()),
                files: vec!["a.rs".into(), "b.rs".into()],
                pr_url: Some("https://github.com/o/r/pull/1".into()),
                notes: Some("Ask first.".into()),
            },
        );
        assert_eq!(
            card.copy_text(),
            "Result: Blocked\n\nNeeds a name.\nBranch: halterio/a\nPull request: https://github.com/o/r/pull/1\nFiles:\n  a.rs\n  b.rs\nNotes: Ask first."
        );
    }

    #[test]
    fn pull_request_numbers_come_from_review_addresses_only() {
        assert_eq!(
            pull_request_number("https://github.com/acme/app/pull/482"),
            Some(482)
        );
        assert_eq!(
            pull_request_number("https://github.com/acme/app/pull/482/files?w=1#diff"),
            None
        );
        assert_eq!(
            pull_request_number("https://github.com/acme/app/pull/482/?w=1"),
            Some(482)
        );
        assert_eq!(
            pull_request_number("https://gitlab.com/acme/app/-/merge_requests/7"),
            Some(7)
        );
        assert_eq!(
            pull_request_number("https://bitbucket.org/acme/app/pull-requests/12"),
            Some(12)
        );
        assert_eq!(pull_request_number("https://github.com/acme/app/issues/3"), None);
        assert_eq!(pull_request_number("not a url"), None);
    }
}
