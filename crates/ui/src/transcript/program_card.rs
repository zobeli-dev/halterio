//! The rows of the agent's terminal calls (DAN-113, `crate::chat_programs`):
//! "Started **backend** in a terminal `docker compose up`" with the
//! program's state at the right ("Running", "Ended", "Exit code 1",
//! "Stopped") and Show on hover; "Read the output of **backend**",
//! "Stopped **backend**", "Listed the session’s programs".
//!
//! Tool outputs never enter the synced transcript, so a `terminal_run`
//! call's program comes from the session's programs: the newest with the
//! same command that started at or after the message
//! ([`model::match_runs`]), matched per frame (a session has few).

use std::rc::Rc;

use super::*;
use crate::chat_programs::{model, widgets};

pub(super) type ShowProgram = Rc<dyn Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App)>;

/// What a terminal call's row shows in place of the generic MCP label.
#[derive(Clone)]
pub(super) struct ProgramCard {
    pub label: model::RowLabel,
    /// A run's command, muted mono after the label.
    pub command: Option<String>,
    /// The matching program's state; none when no program matches.
    pub state: Option<model::RowState>,
    /// Open the drawer on its tab (only when a program matches).
    pub show: Option<ShowProgram>,
}

/// Whether a call is one of the terminal tools (for its glyph).
pub(super) fn is_program_call(call: &ToolCall) -> bool {
    model::is_program_call(call)
}

/// A `terminal_run` row's invocation block: the command, and where.
pub(super) fn run_block(call: &ToolCall) -> Option<String> {
    model::run_block(&model::program_call(call)?)
}

impl Transcript {
    /// Each tool's card, for the terminal calls among `tools` (row
    /// `row_id`); `None` for every other tool.
    pub(super) fn program_cards(
        &mut self,
        row_id: &SharedString,
        tools: &[ToolItem],
        cx: &mut Context<Self>,
    ) -> Vec<Option<ProgramCard>> {
        if !tools.iter().any(|tool| is_program_call(&tool.call)) {
            return vec![None; tools.len()];
        }
        let Some(chat_id) = self.chat_id.clone() else {
            return vec![None; tools.len()];
        };
        let entry_id = row_id
            .rsplit_once('#')
            .map_or(row_id.as_ref(), |(entry, _)| entry)
            .to_string();
        let state = self.state.read(cx);
        let programs = state.chat_programs.programs(&chat_id).to_vec();
        let matched = state
            .transcript
            .iter()
            .rposition(|entry| entry.id == entry_id)
            .map(|ix| {
                let entry = &state.transcript[ix];
                let until = state.transcript.get(ix + 1).map(|next| next.created_at);
                let calls: Vec<model::RunCall> = entry
                    .parts
                    .iter()
                    .filter_map(|part| {
                        let MessagePart::Tool { call, is_error, .. } = part else {
                            return None;
                        };
                        let model::ProgramCall::Run { command, .. } = model::program_call(call)?
                        else {
                            return None;
                        };
                        Some(model::RunCall {
                            part_id: part.id().to_owned(),
                            command,
                            is_error: *is_error,
                        })
                    })
                    .collect();
                model::match_runs(entry.created_at, until, &calls, &programs)
            })
            .unwrap_or_default();
        tools
            .iter()
            .map(|tool| {
                let call = model::program_call(&tool.call)?;
                let label = model::row_label(&call, tool.is_error, &programs);
                let command = match &call {
                    model::ProgramCall::Run { command, .. } => {
                        Some(halterio_proto::view::single_line(command))
                    }
                    _ => None,
                };
                let program = matched
                    .get(&tool.part_id)
                    .and_then(|id| programs.iter().find(|p| &p.terminal_id == id));
                let show = program.map(|program| {
                    let chat_id = chat_id.clone();
                    let terminal_id = program.terminal_id.clone();
                    let show: ShowProgram =
                        Rc::new(cx.listener(move |_, _: &gpui::ClickEvent, _, cx| {
                            cx.stop_propagation();
                            cx.emit(TranscriptEvent::ShowProgram {
                                chat_id: chat_id.clone(),
                                terminal_id: terminal_id.clone(),
                            });
                        }));
                    show
                });
                Some(ProgramCard {
                    label,
                    command,
                    state: program.map(model::RowState::of),
                    show,
                })
            })
            .collect()
    }
}

/// The label, its program's name bold.
pub(super) fn label_text(card: &ProgramCard) -> AnyElement {
    let text = card.label.text();
    match card.label.name_range() {
        Some(range) => gpui::StyledText::new(text)
            .with_highlights([(
                range,
                gpui::HighlightStyle {
                    font_weight: Some(gpui::FontWeight::SEMIBOLD),
                    ..Default::default()
                },
            )])
            .into_any_element(),
        None => SharedString::from(text).into_any_element(),
    }
}

/// The row's right end: the program's state, and Show on hover.
pub(super) fn program_trailing(card: &ProgramCard, theme: &Theme) -> Vec<AnyElement> {
    let mut out = Vec::new();
    if let Some(state) = card.state {
        let (lead, color) = match state {
            model::RowState::Running => (Some(theme.busy), theme.text_muted),
            model::RowState::Failed(_) => (None, theme.danger),
            model::RowState::Ended | model::RowState::Stopped => (None, theme.text_faint),
        };
        out.push(
            div()
                .debug_selector(|| "tool-program-state".into())
                .flex_none()
                .h(px(18.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .text_size(px(11.5))
                .text_color(color)
                .when_some(lead, |row, lead| row.child(widgets::dot(lead, 6.0)))
                .child(SharedString::from(state.text()))
                .into_any_element(),
        );
    }
    if let Some(show) = card.show.clone() {
        out.push(
            widgets::small_button(widgets::ButtonKind::Show, false, theme)
                .id("tool-program-show")
                .debug_selector(|| "tool-program-show".into())
                .aria_label("Show the program")
                .h(px(20.0))
                .opacity(0.0)
                .group_hover("tool-header", |style| style.opacity(1.0))
                .on_click(move |event, window, cx| show(event, window, cx))
                .into_any_element(),
        );
    }
    out
}

#[cfg(feature = "ui-fixture")]
impl Transcript {
    /// Fixtures: open every tool group. False while the rows aren't built.
    pub fn fixture_open_tool_groups(&mut self, cx: &mut Context<Self>) -> bool {
        let mut any = false;
        for row in &self.rows {
            if !matches!(row.kind, RowKind::ToolGroup { .. }) {
                continue;
            }
            any = true;
            self.folds.insert(
                row.id.clone(),
                FoldState {
                    open: Some(true),
                    ..Default::default()
                },
            );
        }
        cx.notify();
        any
    }
}
