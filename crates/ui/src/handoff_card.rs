//! The transcript's handoff card (plan Q10): what a chat carried over when
//! it changed provider — the outgoing provider's summary, the goal, the
//! files touched, the uncommitted changes and the questions left open. It
//! sits under the switch marker and says plainly that the new provider
//! starts from this brief, not from a shared memory. Q12's forks that
//! couldn't resume natively show the same card, as a summary their harness
//! hands itself ([`HandoffCard::fork`]).

use std::sync::Arc;

use gpui::{AnyElement, FontWeight, SharedString, div, prelude::*, px};
use halterio_doc::HandoffBrief;
use halterio_proto::HarnessId;

use crate::theme::Theme;

/// Paths the card lists before "and N more".
const FILES_SHOWN: usize = 5;

/// One `handoff` part, ready to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct HandoffCard {
    pub from: SharedString,
    pub to: SharedString,
    pub from_harness: Option<HarnessId>,
    pub to_harness: Option<HarnessId>,
    pub summary: Option<SharedString>,
    pub goal: Option<SharedString>,
    pub files: Arc<Vec<SharedString>>,
    pub more_files: usize,
    pub diff_stat: Option<SharedString>,
    pub questions: Arc<Vec<SharedString>>,
    /// The whole brief as the new provider read it (Copy).
    pub agent_text: SharedString,
}

impl HandoffCard {
    pub fn new(
        from: &str,
        to: &str,
        from_harness: Option<HarnessId>,
        to_harness: Option<HarnessId>,
        brief: &HandoffBrief,
    ) -> Self {
        let some =
            |text: &str| Some(SharedString::from(text.trim().to_owned())).filter(|t| !t.is_empty());
        Self {
            from: from.to_owned().into(),
            to: to.to_owned().into(),
            from_harness,
            to_harness,
            summary: brief.summary.as_deref().and_then(some),
            goal: some(&brief.goal),
            files: Arc::new(brief.files.iter().cloned().map(Into::into).collect()),
            more_files: brief.more_files,
            diff_stat: brief
                .diff_stat
                .as_deref()
                .and_then(|s| some(&diff_totals(s))),
            questions: Arc::new(
                brief
                    .open_questions
                    .iter()
                    .cloned()
                    .map(Into::into)
                    .collect(),
            ),
            agent_text: brief.render_for_agent(from).into(),
        }
    }

    /// A fork's brief (plan Q12): the same harness on both sides.
    pub fn fork(&self) -> bool {
        self.from == self.to && self.from_harness == self.to_harness
    }

    /// The line under the header: a handoff, not a shared memory.
    pub fn caveat(&self) -> String {
        if self.fork() {
            return format!(
                "{} starts a new session from this brief and the messages above.",
                self.to
            );
        }
        format!(
            "{} starts from this brief and the earlier messages. It doesn’t share {}’s memory.",
            self.to, self.from
        )
    }

    /// Who wrote the summary, or why there is none.
    pub fn summary_note(&self) -> String {
        match &self.summary {
            Some(_) => format!("Summary by {}", self.from),
            None => format!(
                "{} didn’t write a summary. Built from the transcript.",
                self.from
            ),
        }
    }
}

/// `git diff --stat`'s last line ("3 files changed, 10 insertions(+)…"), or
/// the stat itself when it has no totals line.
fn diff_totals(stat: &str) -> String {
    stat.lines()
        .rev()
        .map(str::trim)
        .find(|l| l.contains("changed"))
        .unwrap_or(stat.trim())
        .to_owned()
}

impl HandoffCard {
    /// The muted one-line hint after the providers while the card is folded:
    /// the goal, else the summary's first line.
    pub fn folded_hint(&self) -> Option<SharedString> {
        self.goal.clone().or_else(|| {
            self.summary
                .as_ref()
                .and_then(|s| s.lines().map(str::trim).find(|l| !l.is_empty()))
                .map(|l| SharedString::from(l.to_owned()))
        })
    }
}

/// Clicks on the card's header row (fold / unfold).
pub type ToggleHandler = Box<dyn Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App)>;

/// The card: a neutral wash with a header (`Handoff · [logo] From → [logo]
/// To`, a chevron and Copy). Folded (the default, DAN-114) it is that one
/// line; unfolded it adds the caveat, the summary, then one line per fact.
/// Text wraps. `id` keys the clickable header; `on_toggle` folds it.
pub fn handoff_card(
    card: &HandoffCard,
    id: SharedString,
    open: bool,
    on_toggle: Option<ToggleHandler>,
    theme: &Theme,
) -> AnyElement {
    let accent = theme.accent;
    let provider = |name: SharedString, harness: Option<HarnessId>| {
        div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(5.0))
            .when_some(
                harness.map(crate::pickers::harness_brand_icon),
                |el, (path, tint)| {
                    el.child(
                        crate::icons::icon(path)
                            .size(px(13.0))
                            .flex_none()
                            .text_color(tint.unwrap_or(theme.text_muted)),
                    )
                },
            )
            .child(div().min_w_0().truncate().child(name))
    };
    let header = div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(if open {
            "Collapse the brief"
        } else {
            "Expand the brief"
        })
        .aria_expanded(open)
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(8.0))
        .when(on_toggle.is_some(), |el| el.cursor_pointer())
        .when_some(on_toggle, |el, toggle| el.on_click(toggle))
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
                    crate::icons::icon(crate::icons::ARROW_RIGHT)
                        .size(px(12.0))
                        .text_color(accent),
                ),
        )
        .child(
            div()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(6.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text)
                .child(div().flex_none().child(if card.fork() {
                    "Summary ·"
                } else {
                    "Handoff ·"
                }))
                .child(provider(card.from.clone(), card.from_harness))
                .when(!card.fork(), |el| {
                    el.child(div().flex_none().text_color(theme.text_muted).child("→"))
                        .child(provider(card.to.clone(), card.to_harness))
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(theme.text_faint)
                .when(!open, |el| el.children(card.folded_hint())),
        )
        .child(
            crate::icons::icon(if open {
                crate::icons::ALT_ARROW_UP
            } else {
                crate::icons::ALT_ARROW_DOWN
            })
            .flex_none()
            .size(px(12.0))
            .text_color(theme.text_muted.opacity(0.8)),
        )
        .child(copy_button(card.agent_text.to_string(), accent, theme));

    let line = |icon: &'static str, label: &'static str, body: AnyElement| {
        div()
            .w_full()
            .min_w_0()
            .flex()
            .items_start()
            .gap(px(8.0))
            .child(
                div().flex_none().pt(px(3.0)).child(
                    crate::icons::icon(icon)
                        .size(px(12.0))
                        .text_color(theme.text_muted.opacity(0.8)),
                ),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(64.0))
                    .text_color(theme.text_muted.opacity(0.8))
                    .child(label),
            )
            .child(div().flex_1().min_w_0().child(body))
    };
    let plain = |text: SharedString| {
        div()
            .min_w_0()
            .text_color(theme.text)
            .child(text)
            .into_any_element()
    };
    let mono = |text: SharedString| {
        div()
            .min_w_0()
            .font_family(theme.font_mono.clone())
            .text_color(theme.text_muted)
            .child(text)
            .into_any_element()
    };

    let mut facts: Vec<AnyElement> = Vec::new();
    if let Some(goal) = &card.goal {
        facts.push(
            line(crate::icons::CHAT_ROUND_LINE, "Goal", plain(goal.clone())).into_any_element(),
        );
    }
    if !card.files.is_empty() {
        let mut list = div().min_w_0().flex().flex_col().gap(px(2.0));
        for file in card.files.iter().take(FILES_SHOWN) {
            list = list.child(mono(file.clone()));
        }
        let more = card.files.len().saturating_sub(FILES_SHOWN) + card.more_files;
        if more > 0 {
            list = list.child(
                div()
                    .text_color(theme.text_faint)
                    .child(format!("and {more} more")),
            );
        }
        facts.push(
            line(crate::icons::DOCUMENT, "Files", list.into_any_element()).into_any_element(),
        );
    }
    if let Some(stat) = &card.diff_stat {
        facts
            .push(line(crate::icons::GIT_BRANCH, "Changes", mono(stat.clone())).into_any_element());
    }
    if !card.questions.is_empty() {
        let mut list = div().min_w_0().flex().flex_col().gap(px(2.0));
        for question in card.questions.iter() {
            list = list.child(plain(question.clone()));
        }
        facts.push(
            line(crate::icons::INFO_CIRCLE, "Open", list.into_any_element()).into_any_element(),
        );
    }

    div()
        .pb(px(10.0))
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
                .border_color(theme.border_strong)
                .bg(accent.opacity(0.04))
                .px(px(12.0))
                .py(px(10.0))
                .text_size(px(12.0))
                .child(header)
                .when(open, |el| {
                    el.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .text_color(theme.text_muted)
                            .child(card.caveat()),
                    )
                    .when_some(card.summary.clone(), |el, summary| {
                        el.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .text_size(crate::typography::ui_rems(13.0))
                                .text_color(theme.text)
                                .child(summary),
                        )
                    })
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .text_color(theme.text_faint)
                            .child(card.summary_note()),
                    )
                    .when(!facts.is_empty(), |el| {
                        el.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .pt(px(2.0))
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .children(facts),
                        )
                    })
                }),
        )
        .into_any_element()
}

fn copy_button(text: String, accent: gpui::Hsla, theme: &Theme) -> impl IntoElement {
    let muted = theme.text_muted;
    div()
        .id("handoff-copy")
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
        .tooltip(crate::settings::widgets::text_tooltip("Copy the brief"))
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
    fn the_card_says_it_is_a_handoff_and_who_wrote_the_summary() {
        let brief = HandoffBrief {
            goal: " Add notes ".into(),
            summary: Some("Written; tests next.".into()),
            summary_by: Some("claude-code".into()),
            files: (0..7).map(|i| format!("f{i}.rs")).collect(),
            more_files: 3,
            diff_stat: Some(" a.rs | 2 +-\n 1 file changed, 1 insertion(+), 1 deletion(-)".into()),
            last_diff: None,
            open_questions: vec!["Add a test?".into()],
            note: None,
        };
        let card = HandoffCard::new(
            "Claude Code",
            "Codex",
            Some(HarnessId::ClaudeCode),
            Some(HarnessId::Codex),
            &brief,
        );
        assert_eq!(card.goal.as_deref(), Some("Add notes"));
        assert_eq!(
            card.diff_stat.as_deref(),
            Some("1 file changed, 1 insertion(+), 1 deletion(-)")
        );
        assert_eq!(
            card.caveat(),
            "Codex starts from this brief and the earlier messages. It doesn’t share Claude Code’s memory."
        );
        assert_eq!(card.summary_note(), "Summary by Claude Code");
        assert!(
            card.agent_text
                .starts_with("<handoff_brief from=\"Claude Code\">")
        );
        let fork = HandoffCard::new(
            "Cursor",
            "Cursor",
            Some(HarnessId::Cursor),
            Some(HarnessId::Cursor),
            &HandoffBrief::default(),
        );
        assert_eq!(card.folded_hint().as_deref(), Some("Add notes"));
        assert!(fork.fork());
        assert_eq!(
            fork.caveat(),
            "Cursor starts a new session from this brief and the messages above."
        );
        let bare = HandoffCard::new("Codex", "Claude Code", None, None, &HandoffBrief::default());
        assert!(bare.goal.is_none() && bare.summary.is_none());
        assert!(bare.folded_hint().is_none());
        assert_eq!(
            bare.summary_note(),
            "Codex didn’t write a summary. Built from the transcript."
        );
    }
}
