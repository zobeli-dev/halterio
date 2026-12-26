//! The approval window: what a customization asks for, and the person's
//! answer. A window of its own, with nothing of any customization's in it
//! (no slot, no view: only words Halterio writes from the manifest), so no
//! customization can draw over it or answer it.
//!
//! An agent can't answer it either: the engine takes an Allow only from this
//! app's full-token connection, Computer Use never sends input to Halterio's
//! windows, and Allow arms only after the window has been shown a moment.

use std::time::{Duration, Instant};

use gpui::{
    App, AppContext as _, Bounds, Context, Entity, SharedString, Task, TitlebarOptions, Window,
    WindowBounds, WindowOptions, div, prelude::*, px, size,
};
use halterio_rpc::methods;
use serde_json::json;

use super::Item;
use crate::settings::widgets;
use crate::state::AppState;
use crate::theme::Theme;

/// How long Allow stays inert after the window opens.
pub const ARM_DELAY: Duration = Duration::from_millis(800);

pub struct ApprovalView {
    state: Option<Entity<AppState>>,
    item: Item,
    opened: Instant,
    busy: bool,
    error: Option<SharedString>,
    _arm: Task<()>,
    _task: Option<Task<()>>,
}

/// Open the approval window for `item`.
pub fn open(state: Entity<AppState>, item: Item, cx: &mut App) {
    let options = WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(format!("Allow {}?", item.name).into()),
            ..Default::default()
        }),
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(480.0), px(460.0)),
            cx,
        ))),
        window_background: Theme::of(cx).window_background_appearance(),
        ..Default::default()
    };
    let opened = cx.open_window(options, |_, cx| cx.new(|cx| ApprovalView::new(Some(state), item, cx)));
    if let Err(error) = opened {
        tracing::warn!(%error, "couldn't open the customization approval window");
    }
}

impl ApprovalView {
    /// `state: None` shows it without an engine (fixtures).
    pub fn new(state: Option<Entity<AppState>>, item: Item, cx: &mut Context<Self>) -> Self {
        let arm = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ARM_DELAY).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        });
        Self {
            state,
            item,
            opened: Instant::now(),
            busy: false,
            error: None,
            _arm: arm,
            _task: None,
        }
    }

    fn armed(&self) -> bool {
        self.opened.elapsed() >= ARM_DELAY
    }

    fn decide(&mut self, allow: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || (allow && !self.armed()) {
            return;
        }
        let Some(engine) = self.state.as_ref().and_then(|s| s.read(cx).engine().cloned()) else {
            window.remove_window();
            return;
        };
        self.busy = true;
        cx.notify();
        let params = json!({
            "id": self.item.id,
            "digest": self.item.raw["digest"],
            "allow": allow,
        });
        let handle = window.window_handle();
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = engine.client().call(methods::DECIDE_CUSTOMIZATION, params).await;
            let _ = this.update(cx, |view, cx| {
                view.busy = false;
                match result {
                    Ok(_) => {
                        let _ = handle.update(cx, |_, window, _| window.remove_window());
                    }
                    Err(error) => {
                        view.error = Some(crate::user_error::quiet("save your answer", &error).into());
                        cx.notify();
                    }
                }
            });
        }));
    }

    /// The lines the window shows, from the manifest (Halterio's words).
    pub fn asks(item: &Item) -> Vec<(String, Option<String>)> {
        let list = |key: &str| -> Vec<String> {
            item.raw[key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        };
        let commands = list("commands");
        let hosts = list("hosts");
        let network = list("capabilities").iter().any(|c| c == "network");
        let mut asks = Vec::new();
        for capability in list("capabilities") {
            asks.push(match capability.as_str() {
                "service" => (
                    "Run its code in the background, with no window open".to_owned(),
                    Some("Halterio’s engine runs it when it’s called, and stops it after 5 idle minutes.".to_owned()),
                ),
                "commands" => {
                    let can_change = commands
                        .iter()
                        .any(|c| halterio_customize::guard::commands::risk(c) == halterio_customize::guard::commands::Risk::Anything);
                    (
                        format!("Run {} on this computer as you", commands.join(", ")),
                        Some(if can_change {
                            "These can change your files and, with your sign-ins, push code. Never a shell.".to_owned()
                        } else if network {
                            // Security audit 2026-12-05, LO-10: `cat` and
                            // the like read any file, keys included.
                            "These don’t change files, but they can read any file you can, keys \
                             included, and with internet access send it on. Never a shell."
                                .to_owned()
                        } else {
                            "These don’t change files, but they can read any file you can, keys \
                             included. Never a shell."
                                .to_owned()
                        }),
                    )
                }
                "network" => (
                    if hosts.is_empty() {
                        "Reach any public website".to_owned()
                    } else {
                        format!("Reach {}", hosts.join(", "))
                    },
                    Some(if hosts.iter().any(|h| halterio_customize::guard::net::risky(h)) {
                        "Including this computer or your network, as named.".to_owned()
                    } else {
                        "Never this computer, your network or a cloud’s metadata.".to_owned()
                    }),
                ),
                "window" => (
                    "Replace or hide parts of Halterio’s window".to_owned(),
                    Some(
                        "It can show a session’s row or title differently than Halterio would, also \
                         after an agent edits it."
                            .to_owned(),
                    ),
                ),
                other => (other.to_owned(), None),
            });
        }
        asks
    }
}

impl Render for ApprovalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).for_settings_surface();
        let armed = self.armed() && !self.busy;
        let description = self.item.raw["description"].as_str().unwrap_or_default().to_owned();
        let dir = self.item.raw["dir"].as_str().unwrap_or_default().to_owned();
        let asks = Self::asks(&self.item);
        let _ = window;
        div()
            .size_full()
            .bg(theme.surface)
            .text_color(theme.text)
            .font_family(theme.font_sans.clone())
            .pt(px(Theme::TITLEBAR_HEIGHT))
            .px(px(24.0))
            .pb(px(20.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .text_size(crate::typography::ui_rems(17.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(SharedString::from(format!("Allow “{}”?", self.item.name))),
            )
            .child(
                div()
                    .text_size(crate::typography::ui_rems(12.5))
                    .line_height(crate::typography::ui_rems(18.0))
                    .text_color(theme.text_muted)
                    .child(SharedString::from(if description.is_empty() {
                        "An agent made this customization for this computer. It asks to:".to_owned()
                    } else {
                        format!("{description}\nAn agent made this customization for this computer. It asks to:")
                    })),
            )
            .child(
                widgets::section_card(&theme).mt(px(0.0)).children(asks.into_iter().enumerate().map(
                    |(ix, (what, note))| {
                        widgets::card_row(&theme, ix == 0)
                            .min_h(px(44.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(widgets::row_title(&theme, what))
                                    .when_some(note, |el, note| {
                                        el.child(
                                            div()
                                                .mt(px(2.0))
                                                .text_size(crate::typography::ui_rems(12.0))
                                                .text_color(theme.text_muted)
                                                .child(SharedString::from(note)),
                                        )
                                    }),
                            )
                    },
                )),
            )
            .child(
                div()
                    .text_size(crate::typography::ui_rems(11.5))
                    .text_color(theme.text_faint)
                    .child(SharedString::from(format!("Its code: {dir}"))),
            )
            .child(div().flex_1())
            .when_some(self.error.clone(), |el, error| el.child(widgets::error_strip(&theme, error)))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        widgets::action_button(&theme, widgets::ActionTone::Quiet)
                            .id("customization-decline")
                            .child("Don’t allow")
                            .on_click(cx.listener(|view, _, window, cx| view.decide(false, window, cx))),
                    )
                    .child(
                        widgets::action_button(&theme, widgets::ActionTone::Solid)
                            .id("customization-allow")
                            .when(!armed, |el| el.opacity(0.45).cursor_default())
                            .child("Allow")
                            .on_click(cx.listener(|view, _, window, cx| view.decide(true, window, cx))),
                    ),
            )
    }
}
