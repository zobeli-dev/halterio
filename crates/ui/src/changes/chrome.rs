//! The Changes pane's chrome, drawn the Halterio way: quiet, with the one
//! thing a row is about in the full text tone and everything else stepped
//! back.
//!
//! - a file header leads with the file's *name* (the folder is faint, and a
//!   long path loses its start, never its name), says New / Deleted / Renamed
//!   in a small tag, and leaves out counts that are zero;
//! - a hunk header keeps `@@ -a,b +c,d @@` faint and lifts the function it
//!   sits in;
//! - the summary strip reads like `git diff --shortstat`, with a slim bar for
//!   the share of additions and one for review progress;
//! - an empty pane says what will show up there.
//!
//! Pure element builders: no pane state, so the pull request Files view and
//! the transcript's tool diffs can share them.

use gpui::{AnyElement, Hsla, SharedString, StyledText, TextRun, div, font, prelude::*, px};

use super::{DiffScope, FileDiff, FileStatus, HUNK_HEADER_HEIGHT, add_color, del_color};
use crate::theme::Theme;

/// A file's path for its header: folder faint, name in the text tone.
/// Truncates from the start, so a narrow pane still shows which file it is.
/// `quiet` steps the name back too, for a file already marked viewed.
pub(crate) fn path_label(path: &str, quiet: bool, theme: &Theme) -> gpui::Div {
    let split = path.rfind('/').map(|ix| ix + 1).unwrap_or(0);
    let mono = font(theme.font_mono.clone());
    let run = |len: usize, color: Hsla| TextRun {
        len,
        font: mono.clone(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let name = if quiet { theme.text_muted } else { theme.text };
    let folder = if quiet {
        theme.text_faint.opacity(0.8)
    } else {
        theme.text_faint
    };
    let mut runs = Vec::with_capacity(2);
    if split > 0 {
        runs.push(run(split, folder));
    }
    if split < path.len() {
        runs.push(run(path.len() - split, name));
    }
    div()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis_start()
        .font_family(theme.font_mono.clone())
        .text_size(px(12.0))
        .text_color(name)
        .child(StyledText::new(SharedString::from(path.to_string())).with_runs(runs))
}

/// What a file's tag says, when it is not a plain edit.
pub(crate) fn status_word(status: FileStatus) -> Option<&'static str> {
    match status {
        FileStatus::Added => Some("New"),
        FileStatus::Deleted => Some("Deleted"),
        FileStatus::Renamed => Some("Renamed"),
        FileStatus::Modified => None,
    }
}

/// The small tag after a file's name: New (green), Deleted (red), Renamed
/// (neutral). It stays when the file is collapsed, which the notice row
/// under the header could not.
pub(crate) fn status_tag(status: FileStatus, theme: &Theme) -> Option<AnyElement> {
    let word = status_word(status)?;
    let (bg, text) = match status {
        FileStatus::Added => (add_color(theme).opacity(0.12), add_color(theme)),
        FileStatus::Deleted => (del_color(theme).opacity(0.12), del_color(theme)),
        _ => (theme.ink(0.07), theme.text_muted),
    };
    Some(
        div()
            .flex_none()
            .h(px(16.0))
            .px(px(5.0))
            .flex()
            .items_center()
            .rounded(px(4.0))
            .bg(bg)
            .text_size(px(10.0))
            .line_height(px(12.0))
            .text_color(text)
            .child(SharedString::from(word))
            .into_any_element(),
    )
}

/// `+N` and `−N`, each only when there is something to count. A file with
/// neither (a pure rename, a mode change) shows nothing rather than `+0 −0`.
pub(crate) fn counts(additions: u32, deletions: u32, theme: &Theme) -> Vec<AnyElement> {
    let count = |text: String, color: Hsla| {
        div()
            .flex_none()
            .font_family(theme.font_mono.clone())
            .text_size(px(11.0))
            .text_color(color)
            .child(SharedString::from(text))
            .into_any_element()
    };
    let mut out = Vec::with_capacity(2);
    if additions > 0 {
        out.push(count(format!("+{additions}"), add_color(theme)));
    }
    if deletions > 0 {
        out.push(count(format!("−{deletions}"), del_color(theme)));
    }
    out
}

/// Notices the pane lists under a file's header. New and Deleted are the
/// header's tag there, so only the ones that carry more than a word stay.
pub(crate) fn pane_notices(file: &FileDiff) -> Vec<String> {
    let mut notices = Vec::new();
    if file.status == FileStatus::Renamed {
        let from = file.old_path.as_deref().unwrap_or("?");
        notices.push(format!("Renamed from {from}"));
    }
    if file.binary {
        notices.push("Binary file — contents not shown".to_string());
    }
    notices.extend(file.notices.iter().cloned());
    notices
}

/// `@@ -1,4 +1,5 @@ fn main` → (`@@ -1,4 +1,5 @@`, `fn main`).
pub(crate) fn hunk_header_parts(header: &str) -> (&str, &str) {
    let Some(rest) = header.strip_prefix("@@") else {
        return (header, "");
    };
    match rest.find("@@") {
        Some(end) => {
            let cut = end + 4;
            (header[..cut].trim_end(), header[cut..].trim())
        }
        None => (header, ""),
    }
}

/// One hunk header on the cool wash: the range faint, the enclosing function
/// (when git names one) a step brighter, so the eye lands on where the hunk
/// is rather than on its arithmetic.
pub(crate) fn hunk_header(header: &str, theme: &Theme) -> AnyElement {
    let (range, context) = hunk_header_parts(header);
    div()
        .h(px(HUNK_HEADER_HEIGHT))
        .w_full()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .px(px(Theme::SPACE_LG))
        .bg(theme.diff_hunk_bg)
        .font_family(theme.font_mono.clone())
        .child(
            div()
                .flex_none()
                .text_size(px(10.5))
                .text_color(theme.text_faint.opacity(0.85))
                .child(SharedString::from(range.replace('-', "−"))),
        )
        .when(!context.is_empty(), |el| {
            el.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.0))
                    .text_color(theme.text_muted)
                    .child(SharedString::from(context.to_string())),
            )
        })
        .into_any_element()
}

/// A toolbar button that carries its word as well as its glyph, on the same
/// quiet wash as the scope dropdown. It lives in the titlebar's drag strip,
/// so it occludes and swallows the mouse-down like the icon buttons beside
/// it. The caller adds the click listener and the tooltip.
pub(crate) fn labelled_button(
    id: &'static str,
    icon: &'static str,
    label: &'static str,
    enabled: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .h(px(crate::surface_chrome::CONTROL_SIZE))
        .flex_none()
        .pl(px(7.0))
        .pr(px(9.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .rounded(px(crate::surface_chrome::CONTROL_RADIUS))
        .map(|el| {
            if enabled {
                el.cursor_pointer()
                    .bg(crate::motion::hover_blend(
                        id,
                        crate::theme::wash(0.05),
                        crate::theme::wash(0.14),
                    ))
                    .on_hover(crate::motion::hover_listener(id))
            } else {
                el.bg(crate::theme::wash(0.05))
            }
        })
        .occlude()
        .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
            window.prevent_default()
        })
        .child(
            crate::icons::icon(icon)
                .size(px(13.0))
                .flex_none()
                .text_color(theme.text_muted),
        )
        .child(
            div()
                .text_size(px(12.0))
                .line_height(px(14.0))
                .text_color(theme.text)
                .child(SharedString::from(label)),
        )
}

/// The summary strip's words: what changed, then what it is compared with.
/// `("12 files changed", "uncommitted")`, `("1 file changed", "vs main")`.
pub(crate) fn summary_parts(
    scope: DiffScope,
    count: usize,
    base: Option<&str>,
) -> (String, String) {
    let head = if count == 1 {
        "1 file changed".to_string()
    } else {
        format!("{count} files changed")
    };
    let tail = match scope {
        DiffScope::WorkingTree => "uncommitted".to_string(),
        DiffScope::Branch => base.map(|base| format!("vs {base}")).unwrap_or_default(),
        DiffScope::LatestTurn => "this turn".to_string(),
        DiffScope::Commit => "in this commit".to_string(),
        DiffScope::History => String::new(),
    };
    (head, tail)
}

/// A slim two-tone bar: the share of changed lines that are additions.
pub(crate) fn stat_bar(additions: u32, deletions: u32, theme: &Theme) -> Option<AnyElement> {
    let total = additions + deletions;
    if total == 0 {
        return None;
    }
    const WIDTH: f32 = 36.0;
    // Either side that has lines keeps at least a visible sliver.
    let add = (WIDTH * additions as f32 / total as f32).round().clamp(
        if additions > 0 { 3.0 } else { 0.0 },
        if deletions > 0 { WIDTH - 3.0 } else { WIDTH },
    );
    Some(
        div()
            .flex_none()
            .w(px(WIDTH))
            .h(px(4.0))
            .rounded(px(2.0))
            .overflow_hidden()
            .flex()
            .flex_row()
            .gap(px(if additions > 0 && deletions > 0 {
                1.0
            } else {
                0.0
            }))
            .child(div().w(px(add)).h_full().bg(add_color(theme).opacity(0.85)))
            .child(div().flex_1().h_full().bg(del_color(theme).opacity(0.85)))
            .into_any_element(),
    )
}

/// Review progress for the strip: a slim track and `3 of 12 viewed`. The
/// fill is the accent, the same mark a viewed file's box carries.
pub(crate) fn viewed_progress(viewed: usize, total: usize, theme: &Theme) -> AnyElement {
    const WIDTH: f32 = 36.0;
    let done = total > 0 && viewed >= total;
    let fill = if total == 0 {
        0.0
    } else {
        (WIDTH * viewed as f32 / total as f32)
            .round()
            .clamp(2.0, WIDTH)
    };
    div()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(7.0))
        .child(
            div()
                .flex_none()
                .w(px(WIDTH))
                .h(px(4.0))
                .rounded(px(2.0))
                .overflow_hidden()
                .bg(theme.ink(0.10))
                .child(div().w(px(fill)).h_full().rounded(px(2.0)).bg(theme.accent)),
        )
        .child(
            div()
                .text_size(px(11.0))
                .text_color(if done { theme.text } else { theme.text_muted })
                .child(SharedString::from(if done {
                    format!("All {total} viewed")
                } else {
                    format!("{viewed} of {total} viewed")
                })),
        )
        .into_any_element()
}

/// The pane with nothing to list: a glyph, what is (not) here, and what will
/// show up.
pub(crate) fn empty_state(
    icon: &'static str,
    title: impl Into<SharedString>,
    detail: Option<&'static str>,
    theme: &Theme,
) -> AnyElement {
    div()
        .flex_1()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .px(px(Theme::SPACE_LG))
        .child(
            div()
                .mb(px(4.0))
                .size(px(32.0))
                .rounded(px(Theme::CONTROL_RADIUS))
                .bg(theme.ink(0.05))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    crate::icons::icon(icon)
                        .size(px(16.0))
                        .text_color(theme.text_faint),
                ),
        )
        .child(
            div()
                .text_size(px(12.5))
                .text_color(theme.text_muted)
                .child(title.into()),
        )
        .when_some(detail, |el, detail| {
            el.child(
                div()
                    .max_w(px(280.0))
                    .text_size(px(11.5))
                    .text_color(theme.text_faint)
                    .text_center()
                    .child(SharedString::from(detail)),
            )
        })
        .into_any_element()
}

/// What an empty pane promises, per scope.
pub(crate) fn clean_detail(scope: DiffScope) -> Option<&'static str> {
    match scope {
        DiffScope::WorkingTree => Some("Edits show up here as the agent makes them."),
        DiffScope::Branch => Some("Commits and edits on this branch show up here."),
        DiffScope::LatestTurn => Some("What the agent changes in its next turn shows up here."),
        DiffScope::History | DiffScope::Commit => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hunk_headers_split_into_range_and_context() {
        assert_eq!(
            hunk_header_parts("@@ -1,4 +1,5 @@ fn main"),
            ("@@ -1,4 +1,5 @@", "fn main")
        );
        assert_eq!(hunk_header_parts("@@ -7 +9 @@"), ("@@ -7 +9 @@", ""));
        assert_eq!(
            hunk_header_parts("@@ -1 +1 @@   impl Changes {  "),
            ("@@ -1 +1 @@", "impl Changes {")
        );
        // Not a hunk header: shown whole.
        assert_eq!(hunk_header_parts("garbage"), ("garbage", ""));
        assert_eq!(
            hunk_header_parts("@@ unterminated"),
            ("@@ unterminated", "")
        );
    }

    #[test]
    fn the_summary_reads_like_a_shortstat() {
        assert_eq!(
            summary_parts(DiffScope::WorkingTree, 1, None),
            ("1 file changed".into(), "uncommitted".into())
        );
        assert_eq!(
            summary_parts(DiffScope::Branch, 12, Some("main")),
            ("12 files changed".into(), "vs main".into())
        );
        assert_eq!(
            summary_parts(DiffScope::Branch, 2, None),
            ("2 files changed".into(), String::new())
        );
        assert_eq!(summary_parts(DiffScope::LatestTurn, 3, None).1, "this turn");
        assert_eq!(
            summary_parts(DiffScope::Commit, 3, None).1,
            "in this commit"
        );
    }

    #[test]
    fn new_and_deleted_are_the_tag_not_a_notice() {
        let mut file = super::super::parse_patch(
            "diff --git a/new.rs b/new.rs\nnew file mode 100644\n--- /dev/null\n+++ b/new.rs\n@@ -0,0 +1 @@\n+one\n",
        )
        .remove(0);
        assert_eq!(file.status, FileStatus::Added);
        assert_eq!(status_word(file.status), Some("New"));
        assert!(pane_notices(&file).is_empty());

        file.status = FileStatus::Renamed;
        file.old_path = Some("old.rs".into());
        file.binary = true;
        assert_eq!(
            pane_notices(&file),
            vec![
                "Renamed from old.rs".to_string(),
                "Binary file — contents not shown".to_string()
            ]
        );
        assert_eq!(status_word(FileStatus::Modified), None);
    }
}
