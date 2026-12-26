//! Icons and tints for templates, triggers, outputs and tools.

use gpui::{AnyElement, Hsla, IntoElement, ParentElement as _, Styled as _, div, px};
use halterio_proto::HarnessId;
use halterio_proto::automations::{GitEvent, PrEvent, Trigger};

use crate::icons;
use crate::theme::Theme;

fn hex(value: u32) -> Hsla {
    gpui::rgb(value).into()
}

/// A brand or template tint as `theme` paints it. The tints are picked for
/// the dark cards; on a light card most sit near 1.5:1, so light themes
/// darken each one until it reads at 3:1 (the floor for icons) on the card
/// and on the shell. Hue and saturation stay.
fn tint(value: u32, theme: &Theme) -> Hsla {
    let color = hex(value);
    if !theme.appearance.is_light() {
        return color;
    }
    let reads = |color: Hsla| {
        [theme.surface_card, theme.surface, theme.bg]
            .into_iter()
            .all(|surface| crate::theme::contrast_ratio(color, surface) >= 3.0)
    };
    let mut darker = color;
    while !reads(darker) && darker.l > 0.05 {
        darker.l -= 0.01;
    }
    darker
}

/// A template card's glyph and its tint.
pub(super) fn template(key: &str, theme: &Theme) -> (&'static str, Hsla) {
    match key {
        "bug" => (icons::AUTOMATION_BUG, tint(0x60A5FA, theme)),
        "review" => (icons::PULL_REQUEST, tint(0xA78BFA, theme)),
        "wrench" => (icons::AUTOMATION_WRENCH, tint(0xF59E0B, theme)),
        "search" => (icons::MAGNIFER, tint(0x8B5CF6, theme)),
        "mail" => (icons::AUTOMATION_MAIL, tint(0xD8A4E6, theme)),
        "shield" => (icons::AUTOMATION_SHIELD, tint(0x5B9CF5, theme)),
        "package" => (icons::AUTOMATION_PACKAGE, tint(0xFB923C, theme)),
        "check" => (icons::AUTOMATION_CHECK, tint(0x38BDF8, theme)),
        "chat" => (icons::CHAT_ROUND_LINE, tint(0x2DD4BF, theme)),
        "book" => (icons::AUTOMATION_BOOK, tint(0xF0997B, theme)),
        "branch" => (icons::GIT_BRANCH, tint(0x34D399, theme)),
        "alert" => (icons::DANGER_TRIANGLE, tint(0xF87171, theme)),
        "list" => (icons::CHECKLIST, tint(0x818CF8, theme)),
        "calendar" => (icons::CALENDAR, tint(0xFACC15, theme)),
        "tag" => (icons::TAG, tint(0xA3E635, theme)),
        _ => (icons::CLOCK_CIRCLE, tint(0x94A3B8, theme)),
    }
}

/// A trigger or output chip's glyph; `None` tints with the text.
pub(super) fn chip(key: &str, theme: &Theme) -> (&'static str, Option<Hsla>) {
    match key {
        "schedule" => (icons::CLOCK_CIRCLE, None),
        "github" => (icons::GITHUB_MARK, None),
        "git" => (icons::GIT_BRANCH, None),
        "inbox" => (icons::AUTOMATION_INBOX, None),
        other => tool(other, theme),
    }
}

/// A tool's mark.
pub(crate) fn tool(kind: &str, theme: &Theme) -> (&'static str, Option<Hsla>) {
    match kind {
        "slack" => (icons::SLACK_MARK, Some(tint(0xE01E5A, theme))),
        "linear" => (icons::LINEAR_MARK, Some(tint(0x7C83FF, theme))),
        "sentry" => (icons::SENTRY_MARK, Some(tint(0xA78BFA, theme))),
        "notion" => (icons::NOTION_MARK, None),
        "memory" => (icons::AUTOMATION_BOOKMARK, Some(tint(0xFACC15, theme))),
        _ => (icons::AUTOMATION_PLUG, None),
    }
}

/// A trigger's glyph.
pub(super) fn trigger(trigger: &Trigger) -> &'static str {
    match trigger {
        Trigger::Schedule(_) => icons::CLOCK_CIRCLE,
        Trigger::Pr(_) => icons::GITHUB_MARK,
        Trigger::Linear(_) => icons::LINEAR_MARK,
        Trigger::Folder(_) => icons::FOLDER_WITH_FILES,
        Trigger::Automation(_) => icons::RETURN,
        Trigger::Git(g) if g.events.contains(&GitEvent::TagCreated) => icons::TAG,
        Trigger::Git(_) => icons::GIT_BRANCH,
        Trigger::Manual => icons::ACTION_PLAY,
        Trigger::Webhook(_) => icons::GLOBE,
    }
}

pub(super) fn pr_event_label(event: PrEvent) -> &'static str {
    match event {
        PrEvent::Opened => "Pull request opened",
        PrEvent::Pushed => "Pull request updated",
        PrEvent::Merged => "Pull request merged",
        PrEvent::LabelAdded => "Label added",
        PrEvent::ReviewRequested => "Review requested",
        PrEvent::ReviewSubmitted => "Review submitted",
        PrEvent::ReviewComment => "Review comment",
        PrEvent::CiFailed => "CI failed",
        PrEvent::CiPassed => "CI passed",
        PrEvent::CommentCommand => "/halterio comment",
    }
}

/// A glyph, tinted, at `size`.
pub(crate) fn glyph(path: &'static str, tint: Hsla, size: f32) -> AnyElement {
    icons::icon(path)
        .size(px(size))
        .flex_none()
        .text_color(tint)
        .into_any_element()
}

/// The harness's brand mark.
pub(super) fn harness(theme: &Theme, harness: HarnessId, size: f32) -> AnyElement {
    let (path, tint) = crate::pickers::harness_brand_icon(harness);
    glyph(path, tint.unwrap_or(theme.text_muted), size)
}

/// A glyph in a soft square tile (template cards, tool rows).
pub(crate) fn tile(theme: &Theme, path: &'static str, tint: Option<Hsla>, size: f32) -> AnyElement {
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(size * 0.28))
        .bg(match tint {
            Some(t) => t.opacity(0.14),
            None => theme.wash(0.08),
        })
        .flex()
        .items_center()
        .justify_center()
        .child(glyph(path, tint.unwrap_or(theme.text), size * 0.56))
        .into_any_element()
}
