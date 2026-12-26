//! The programs line above the composer: one quiet line, like "Waiting on
//! …" and the sandbox line, for a session whose agent has programs running
//! ("Running `docker compose up` · 4 min · Stop", or "3 programs running ·
//! backend · portal admin :4200 · worker"), or one that failed and nobody
//! looked yet ("portal admin :4200 ended with exit code 1 · Show"). Programs
//! that end with exit code 0, or are stopped, leave it without a word. A
//! click on the line opens the drawer on that program's tab.
//!
//! It sits under the sandbox line, the nearest of the lines to the
//! composer; the trays (checklist, goal, queue) stay tucked against it.

use std::time::Duration;

use gpui::{AnyElement, Context, SharedString, Window, div, prelude::*, px};

use super::model::{self, LineView};
use super::widgets::{self, ButtonKind};
use crate::composer::{Composer, ComposerEvent};
use crate::theme::Theme;

/// How often a running line's age ticks.
const TICK: Duration = Duration::from_secs(15);

impl Composer {
    /// Keep the age current while something runs; stop once nothing does.
    fn tick_programs_line(&mut self, running: bool, cx: &mut Context<Self>) {
        if !running {
            self.programs_tick = None;
            return;
        }
        if self.programs_tick.is_some() {
            return;
        }
        self.programs_tick = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        }));
    }

    pub(crate) fn render_programs_line(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // A side chat's composer belongs to the main session's pane.
        let shown = (!self.side_chat)
            .then(|| {
                let state = self.state.read(cx);
                let chat = state.selected_chat_row()?;
                let now_ms = chrono::Utc::now().timestamp_millis().max(0) as u64;
                let programs = state.chat_programs.programs(&chat.id);
                let view = model::line_view(programs, state.chat_programs.looked_at(), now_ms)?;
                let stopping = match &view {
                    LineView::One { terminal_id, .. } => {
                        state.chat_programs.is_stopping(terminal_id)
                    }
                    _ => false,
                };
                Some((chat.id.clone(), view, stopping))
            })
            .flatten();
        let Some((chat_id, view, stopping)) = shown else {
            self.tick_programs_line(false, cx);
            return None;
        };
        self.tick_programs_line(!matches!(view, LineView::Failed { .. }), cx);
        let theme = Theme::of(cx).clone();
        let target = view.target().to_owned();
        let sep = || {
            div()
                .flex_none()
                .text_color(theme.text_faint)
                .child("\u{b7}")
        };
        let open_chat = chat_id.clone();
        let mut row = div()
            .id("programs-line")
            .debug_selector(|| "programs-line".into())
            .max_w_full()
            .min_w_0()
            .flex()
            .flex_row()
            .flex_wrap()
            .justify_center()
            .items_center()
            .gap_x(px(6.0))
            .gap_y(px(2.0))
            .cursor_pointer()
            .role(gpui::Role::Button)
            .tab_index(0)
            .focus_visible(|style| style.underline())
            .tooltip(crate::settings::widgets::text_tooltip(
                "Show in the terminal",
            ))
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(ComposerEvent::ShowProgram {
                    chat_id: open_chat.clone(),
                    terminal_id: target.clone(),
                });
            }));
        match view {
            LineView::One {
                terminal_id,
                command,
                age,
            } => {
                row = row
                    .aria_label(SharedString::from(format!("Running {command}, {age}")))
                    .child(widgets::dot(theme.busy, 7.0))
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme.text_muted)
                            .child("Running"),
                    )
                    .child(
                        div()
                            .min_w(px(96.0))
                            .max_w_full()
                            .truncate()
                            .font_family(theme.font_mono.clone())
                            .text_size(crate::typography::ui_rems(11.5))
                            .text_color(theme.text)
                            .child(SharedString::from(command)),
                    )
                    .child(sep())
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme.text_muted)
                            .child(SharedString::from(age)),
                    )
                    .child(
                        widgets::small_button(ButtonKind::Stop, stopping, &theme)
                            .id("programs-line-stop")
                            .debug_selector(|| "programs-line-stop".into())
                            .aria_label("Stop the program")
                            .ml(px(2.0))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if !stopping {
                                    super::stop_program(&this.state, &chat_id, &terminal_id, cx);
                                }
                            })),
                    );
            }
            LineView::Several {
                count, names, more, ..
            } => {
                let label = model::running_count(count);
                row = row
                    .aria_label(SharedString::from(format!("{label}: {}", names.join(", "))))
                    .child(widgets::dot(theme.busy, 7.0))
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme.text_muted)
                            .child(SharedString::from(label)),
                    );
                for name in names {
                    row = row.child(sep()).child(
                        div()
                            .flex_none()
                            .max_w(px(180.0))
                            .truncate()
                            .text_color(theme.text_faint)
                            .child(SharedString::from(name)),
                    );
                }
                if more > 0 {
                    row = row.child(
                        div()
                            .flex_none()
                            .text_color(theme.text_faint)
                            .child(SharedString::from(format!("+{more}"))),
                    );
                }
            }
            LineView::Failed {
                terminal_id,
                name,
                code,
            } => {
                let failed = model::failed_text(code);
                row = row
                    .aria_label(SharedString::from(format!("{name} {failed}")))
                    .child(widgets::dot(theme.danger, 7.0))
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(220.0))
                            .truncate()
                            .text_color(theme.text)
                            .child(SharedString::from(name)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme.danger)
                            .child(SharedString::from(failed)),
                    )
                    .child(
                        widgets::small_button(ButtonKind::Show, false, &theme)
                            .id("programs-line-show")
                            .debug_selector(|| "programs-line-show".into())
                            .aria_label("Show the program")
                            .ml(px(2.0))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.stop_propagation();
                                cx.emit(ComposerEvent::ShowProgram {
                                    chat_id: chat_id.clone(),
                                    terminal_id: terminal_id.clone(),
                                });
                            })),
                    );
            }
        }
        Some(
            div()
                .debug_selector(|| "programs-line-row".into())
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .px(px(24.0))
                .pb(px(6.0))
                .text_size(crate::typography::ui_rems(13.0))
                .child(row)
                .into_any_element(),
        )
    }
}
