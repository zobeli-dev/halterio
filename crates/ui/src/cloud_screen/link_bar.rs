//! The Cloud browser's "open a link" field.
//!
//! The stream takes no paste (its host's page has no clipboard), so an
//! address can't be put into the streamed browser from here. This field, and
//! a localhost link clicked in a session (`shell/remote_page`), send it
//! through the edge instead (`CloudComputerOpenLink`), and the computer opens
//! it: `localhost` is the computer's own.
//!
//! A link given before the browser is on screen waits for it. It never
//! starts a computer.

use gpui::{
    AnyElement, AppContext, Context, Entity, Focusable, IntoElement, KeyDownEvent, MouseButton,
    SharedString, Subscription, Task, Window, div, prelude::*, px,
};
use halterio_proto::ScreenView;
use halterio_rpc::methods;

use super::{CloudScreen, Phase};
use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::theme::Theme;
use crate::{icons, surface_chrome};

pub(super) struct LinkBar {
    input: Entity<ComposerInput>,
    /// Sent once the browser shows.
    queued: Option<String>,
    /// Why the last link didn't open.
    problem: Option<SharedString>,
    /// The computer's own id, as the edge knows it.
    computer: Option<String>,
    sending: Option<Task<()>>,
    _sub: Subscription,
}

impl LinkBar {
    pub(super) fn new(cx: &mut Context<CloudScreen>) -> Self {
        let input = cx.new(|cx| {
            ComposerInput::with_context("Open a link or localhost:3000", "PaletteSearch", cx)
                .with_text_metrics(11.0, 16.0)
                .with_single_line()
                .with_accessibility_role(gpui::Role::TextInput)
        });
        let sub = cx.subscribe(&input, |this, _, event, cx| {
            if matches!(event, ComposerInputEvent::Edited) && this.link.problem.take().is_some() {
                cx.notify();
            }
        });
        Self {
            input,
            queued: None,
            problem: None,
            computer: None,
            sending: None,
            _sub: sub,
        }
    }

    pub(super) fn set_computer(&mut self, id: &str) {
        self.computer = Some(id.to_owned());
    }
}

impl CloudScreen {
    /// Open `address` in the computer's browser: now if it is on screen,
    /// otherwise as soon as it is.
    pub fn open_link(&mut self, address: &str, window: &mut Window, cx: &mut Context<Self>) {
        let url = match crate::browser::model::normalize_address(address) {
            Ok(url) => url,
            Err(message) => {
                self.link.problem = Some(message.into());
                cx.notify();
                return;
            }
        };
        self.link.problem = None;
        self.link
            .input
            .update(cx, |input, cx| input.set_text(url.clone(), cx));
        self.link.queued = Some(url);
        if matches!(self.phase, Phase::Failed(_)) {
            self.reconnect(window, cx);
        }
        self.send_queued_link(cx);
        cx.notify();
    }

    /// The browser is up (here or in another window): hand it the link that
    /// waits.
    pub(super) fn send_queued_link(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.phase, Phase::Live | Phase::Elsewhere) {
            return;
        }
        let (Some(id), Some(engine)) = (
            self.link.computer.clone(),
            self.state.read(cx).engine().cloned(),
        ) else {
            return;
        };
        let Some(url) = self.link.queued.take() else {
            return;
        };
        self.link.sending = Some(cx.spawn(async move |this, cx| {
            let sent = engine
                .client()
                .call(
                    methods::CLOUD_COMPUTER_OPEN_LINK,
                    serde_json::json!({ "id": id, "url": url }),
                )
                .await;
            this.update(cx, |this, cx| {
                this.link.sending = None;
                match sent {
                    // The page is on screen now; the field is free again,
                    // unless the next address is being typed.
                    Ok(_) if this.link.input.read(cx).text() == url => this
                        .link
                        .input
                        .update(cx, |input, cx| input.set_text(String::new(), cx)),
                    Ok(_) => {}
                    Err(error) => {
                        this.link.problem = Some(
                            crate::user_error::rpc("open the link in the Cloud browser", &error)
                                .into(),
                        );
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn submit_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.link.input.read(cx).text().to_owned();
        self.open_link(&text, window, cx);
    }

    /// The field in the toolbar: only for the browser, which is what opens
    /// a link.
    pub(super) fn render_link_field(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.view != ScreenView::Browser {
            return None;
        }
        let empty = self.link.input.read(cx).text().trim().is_empty();
        let field = surface_chrome::input()
            .id("cloud-screen-link")
            .debug_selector(|| "cloud-screen-link".into())
            .when(self.link.problem.is_some(), |el| {
                el.border_1().border_color(theme.danger)
            })
            // The stream's native page holds the keyboard until told.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.browser.read(cx).release_keyboard();
                    window.focus(&this.link.input.focus_handle(cx), cx);
                }),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let mods = event.keystroke.modifiers;
                if event.keystroke.key == "enter" && !mods.shift && !mods.control && !mods.platform
                {
                    this.submit_link(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(16.0))
                    .overflow_hidden()
                    .child(self.link.input.clone()),
            )
            .when(!empty, |el| {
                el.child(
                    div()
                        .id("cloud-screen-link-go")
                        .debug_selector(|| "cloud-screen-link-go".into())
                        .size(px(18.0))
                        .flex_none()
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .role(gpui::Role::Button)
                        .aria_label("Open the link")
                        .hover(|s| s.bg(crate::theme::wash(0.10)))
                        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                        .on_click(cx.listener(|this, _, window, cx| this.submit_link(window, cx)))
                        .tooltip(crate::settings::widgets::text_tooltip("Open the link"))
                        .child(
                            icons::icon(icons::RETURN)
                                .size(px(12.0))
                                .text_color(theme.text_muted),
                        ),
                )
            });
        Some(field.into_any_element())
    }

    /// Why the last link didn't open, under the toolbar.
    pub(super) fn render_link_problem(&self, theme: &Theme) -> Option<AnyElement> {
        let problem = self.link.problem.clone()?;
        Some(
            div()
                .id("cloud-screen-link-problem")
                .role(gpui::Role::Alert)
                .flex_none()
                .px(px(12.0))
                .py(px(8.0))
                .text_size(crate::typography::ui_rems(11.0))
                .text_color(theme.danger)
                .child(problem)
                .into_any_element(),
        )
    }

    /// The link that waits for the browser, for tests.
    #[cfg(test)]
    pub(crate) fn queued_link(&self) -> Option<&str> {
        self.link.queued.as_deref()
    }

    /// Say why a link didn't open, for fixtures.
    #[cfg(feature = "cloud-screen-fixture")]
    pub fn fixture_link(&mut self, text: &str, problem: Option<&str>, cx: &mut Context<Self>) {
        self.link
            .input
            .update(cx, |input, cx| input.set_text(text.to_owned(), cx));
        // After the edit above is heard, which clears it.
        let problem = problem.map(|problem| SharedString::from(problem.to_owned()));
        let this = cx.entity();
        cx.defer(move |cx| {
            this.update(cx, |this, cx| {
                this.link.problem = problem;
                cx.notify();
            })
        });
    }
}
