//! The sandbox line above the composer (docs/design/cloud-sandboxes.md
//! §10.7): one quiet line for a session whose agent has a sandbox, saying
//! what it is doing ("Sandbox · running `cargo test` · 8 cores · 4 min"),
//! with Stop while a run goes. The whole line opens the Sandbox surface in
//! the side pane. Changes a run made that weren't applied get a short line
//! of their own, with the host's reason cut short, and Review. A deleted
//! sandbox's line says so quietly, with the host's words and no Stop. A
//! session with several sandboxes gets one line that counts them ("3
//! sandboxes · 2 running"); the pane shows each.
//!
//! It sits under the "Waiting on" line (`waiting_line.rs`) and reads like it:
//! centered, muted, colour only for what runs and for a failure.

use std::time::Duration;

use gpui::{AnyElement, Context, SharedString, Window, div, prelude::*, px};
use halterio_rpc::methods;

use super::model::{self, LineLead};
use crate::composer::{Composer, ComposerEvent};
use crate::theme::Theme;

/// How often a running line's time ticks.
const TICK: Duration = Duration::from_secs(15);

impl Composer {
    /// The selected session's sandbox record, while the line has something
    /// to say.
    fn shown_sandbox(
        &self,
        cx: &gpui::App,
    ) -> Option<halterio_proto::cloud_sandbox::SessionSandbox> {
        let state = self.state.read(cx);
        let chat = state.selected_chat_row()?;
        state.cloud_sandbox(&chat.id).cloned()
    }

    /// Stop one run, on the session's host.
    fn stop_sandbox_run(
        &mut self,
        chat_id: String,
        host: String,
        run_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        if !self.sandbox_stopping.insert(run_id.clone()) {
            return;
        }
        let mut params = serde_json::json!({ "chatId": chat_id, "runId": run_id });
        if !host.is_empty() {
            params["targetDeviceId"] = host.into();
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::CLOUD_SANDBOX_STOP_RUN, params)
                .await;
            this.update(cx, |composer, cx| {
                composer.sandbox_stopping.remove(&run_id);
                if let Err(error) = result {
                    composer.failure = Some(crate::user_error::rpc("stop the run", &error).into());
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Keep a running line's minutes current, and stop once nothing runs.
    fn tick_sandbox_line(&mut self, running: bool, cx: &mut Context<Self>) {
        if !running {
            self.sandbox_tick = None;
            return;
        }
        if self.sandbox_tick.is_some() {
            return;
        }
        self.sandbox_tick = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        }));
    }

    pub(crate) fn render_sandbox_line(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Some(record) = self.shown_sandbox(cx) else {
            self.tick_sandbox_line(false, cx);
            return None;
        };
        let now_ms = chrono::Utc::now().timestamp_millis();
        let line = model::line_view(&record, now_ms);
        self.tick_sandbox_line(
            line.as_ref().is_some_and(|line| line.stop_run.is_some()),
            cx,
        );
        let theme = Theme::of(cx).clone();
        let held = model::held_view_all(&record);
        if line.is_none() && held.is_none() {
            return None;
        }
        let mut column = div()
            .debug_selector(|| "sandbox-line".into())
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(2.0))
            .px(px(24.0))
            .pb(px(6.0))
            .text_size(crate::typography::ui_rems(13.0));
        if let Some(line) = line {
            column = column.child(self.sandbox_state_row(&record, line, &theme, cx));
        }
        if let Some(held) = held {
            column = column.child(held_row(&held, &theme, cx));
        }
        Some(column.into_any_element())
    }

    fn sandbox_state_row(
        &mut self,
        record: &halterio_proto::cloud_sandbox::SessionSandbox,
        line: model::LineView,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let lead: AnyElement = match line.lead {
            // The accent only while something runs.
            LineLead::Busy
                if record.all().any(|s| {
                    s.state == halterio_proto::cloud_sandbox::SessionSandboxState::Running
                }) =>
            {
                crate::loaders::wing_spinner_mono(
                    "sandbox-line-wings",
                    2.5,
                    theme.accent,
                    cx.entity_id(),
                    cx,
                )
                .into_any_element()
            }
            LineLead::Busy => crate::loaders::wing_spinner(
                "sandbox-line-wings",
                2.5,
                theme.glyph,
                cx.entity_id(),
                cx,
            )
            .into_any_element(),
            LineLead::Quiet => crate::icons::icon(crate::icons::SANDBOX)
                .size(px(13.0))
                .text_color(theme.text_faint)
                .into_any_element(),
            LineLead::Failed => crate::icons::icon(crate::icons::SANDBOX)
                .size(px(13.0))
                .text_color(theme.danger)
                .into_any_element(),
        };
        let dot = || {
            div()
                .flex_none()
                .text_color(theme.text_faint)
                .child("\u{b7}")
        };
        let failed = line.lead == LineLead::Failed;
        let mut row = div()
            .id("sandbox-line-state")
            .debug_selector(|| "sandbox-line-state".into())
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
            .aria_label(SharedString::from(format!(
                "{} — open the Sandbox surface",
                line.text
            )))
            .tab_index(0)
            .focus_visible(|style| style.underline())
            .tooltip(crate::settings::widgets::text_tooltip("Open the sandbox"))
            .on_click(cx.listener(|_, _, _, cx| {
                cx.emit(ComposerEvent::OpenSandbox { run_id: None });
            }))
            .child(div().flex_none().child(lead))
            .child(
                div()
                    .flex_none()
                    .text_color(if failed {
                        theme.danger
                    } else {
                        theme.text_muted
                    })
                    .hover(|style| style.underline())
                    .child(SharedString::from(line.text.clone())),
            );
        if let Some(command) = line.command.clone() {
            row = row.child(
                div()
                    .min_w(px(96.0))
                    .max_w_full()
                    .truncate()
                    .font_family(theme.font_mono.clone())
                    .text_size(crate::typography::ui_rems(11.5))
                    .text_color(theme.text)
                    .child(SharedString::from(command)),
            );
        }
        for part in &line.trail {
            row = row.child(dot()).child(
                div()
                    .flex_none()
                    .text_color(theme.text_muted)
                    .child(SharedString::from(part.clone())),
            );
        }
        if let Some(message) = line.message.clone() {
            row = row.child(dot()).child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.text_faint)
                    .child(SharedString::from(message)),
            );
        }
        if let Some(run_id) = line.stop_run.clone() {
            let stopping = self.sandbox_stopping.contains(&run_id);
            let muted = theme.text_muted;
            let chat_id = record.session_id.clone();
            let host = record.host_device_id.clone();
            row = row.child(dot()).child(
                div()
                    .id("sandbox-line-stop")
                    .debug_selector(|| "sandbox-line-stop".into())
                    .flex_none()
                    .role(gpui::Role::Button)
                    .aria_label("Stop the run")
                    .tab_index(0)
                    .focus_visible(|style| style.underline())
                    .text_color(theme.text_faint)
                    .when(!stopping, |el| {
                        el.cursor_pointer()
                            .hover(move |style| style.text_color(muted))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.stop_sandbox_run(
                                    chat_id.clone(),
                                    host.clone(),
                                    run_id.clone(),
                                    cx,
                                );
                            }))
                    })
                    .child(if stopping { "Stopping\u{2026}" } else { "Stop" }),
            );
        }
        row.into_any_element()
    }
}

/// "3 changed files weren’t applied · The folder changed while it ran. ·
/// Review", the reason cut short (the pane has it whole).
fn held_row(held: &model::HeldView, theme: &Theme, cx: &mut Context<Composer>) -> AnyElement {
    let accent = theme.accent;
    let dot = || {
        div()
            .flex_none()
            .text_color(theme.text_faint)
            .child("\u{b7}")
    };
    div()
        .debug_selector(|| "sandbox-line-held".into())
        .max_w_full()
        .min_w_0()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(
            crate::icons::icon(crate::icons::DANGER_TRIANGLE)
                .size(px(12.0))
                .flex_none()
                .text_color(theme.warning),
        )
        .child(
            div()
                .flex_none()
                .text_color(theme.text_muted)
                .child(SharedString::from(model::held_line(held.files))),
        )
        .when_some(held.reason.clone(), |row, reason| {
            row.child(dot()).child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.text_faint)
                    .child(SharedString::from(model::end_truncate(
                        &reason,
                        model::LINE_REASON_CHARS,
                    ))),
            )
        })
        .child(dot())
        .child(
            div()
                .id("sandbox-line-review")
                .debug_selector(|| "sandbox-line-review".into())
                .flex_none()
                .role(gpui::Role::Button)
                .tab_index(0)
                .cursor_pointer()
                .text_color(accent)
                .hover(|style| style.underline())
                .focus_visible(|style| style.underline())
                .child("Review")
                .on_click(cx.listener(|_, _, _, cx| {
                    cx.emit(ComposerEvent::OpenSandbox { run_id: None });
                })),
        )
        .into_any_element()
}
