//! Settings → Computer Use: the on/off switch and a viewport of what the
//! agent last saw.
//!
//! Everything else lives in the engine (`halterio_engine::computer_use`):
//! capture, input, the one-action-at-a-time rule and the switch's state. The
//! page streams `WatchComputerUse` and writes `SetComputerUseEnabled`; it
//! never captures or injects anything itself. The engine saves the main
//! switch, so it outlasts an engine restart; the page follows the engine
//! connection, so a restarted engine (an update) is watched afresh.
//!
//! On macOS the page also lists the Screen Recording and Accessibility
//! permissions the engine reports. They are granted in System Settings, so
//! while one is missing the page asks for `ComputerUseStatus` (which re-reads
//! them) every few seconds.

use std::sync::Arc;

use base64::Engine as _;
use gpui::{
    AnyElement, Context, Entity, ObjectFit, SharedString, Task, Window, div, img, prelude::*, px,
};

use halterio_engine::computer_use::{ComputerUseView, FrameKind, Permission, PermissionKind};
use halterio_rpc::{RpcError, methods};

use super::widgets;
use crate::popover;
use crate::state::AppState;
use crate::theme::Theme;

const VIEWPORT_HEIGHT: f32 = 340.0;
/// How often a missing OS permission is checked again.
const PERMISSION_POLL: std::time::Duration = std::time::Duration::from_secs(2);
/// The background engine outlives the app, so after an update or a rebuild
/// the app can be talking to an engine that predates Computer Use.
const OUTDATED_ENGINE: &str = "The running Halterio engine is older than this app and has no \
     Computer Use. Quit Halterio, end the halterio-engine process, and open Halterio again.";

pub struct ComputerUsePage {
    state: Entity<AppState>,
    scroll: widgets::PageScroll,
    view: Option<ComputerUseView>,
    /// The decoded frame the viewport shows, keyed by frame id.
    image: Option<(u64, Arc<gpui::Image>)>,
    error: Option<String>,
    pending: Option<bool>,
    personal_pending: Option<bool>,
    secrets_pending: Option<bool>,
    hidden_pending: Option<bool>,
    /// The engine does not know the Computer Use methods.
    outdated: bool,
    /// The connection `watch_task` streams from.
    watched: Option<crate::state::EngineHandle>,
    watch_task: Option<Task<()>>,
    toggle_task: Option<Task<()>>,
    /// Of its own: closing the apps on the hidden desktop takes a while.
    hidden_task: Option<Task<()>>,
    /// Re-checks OS permissions while one is missing.
    permission_task: Option<Task<()>>,
    _state_sub: Option<gpui::Subscription>,
}

impl ComputerUsePage {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let sub = cx.observe(&state, |page: &mut Self, _, cx| page.watch(cx));
        let mut page = Self::detached(state, None, cx);
        page._state_sub = Some(sub);
        page.watch(cx);
        page
    }

    /// A page showing `view` without an engine (fixtures).
    pub fn detached(
        state: Entity<AppState>,
        view: Option<ComputerUseView>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut page = Self {
            state,
            scroll: widgets::PageScroll::default(),
            view: None,
            image: None,
            error: None,
            pending: None,
            personal_pending: None,
            secrets_pending: None,
            hidden_pending: None,
            outdated: false,
            watched: None,
            watch_task: None,
            toggle_task: None,
            hidden_task: None,
            permission_task: None,
            _state_sub: None,
        };
        if let Some(view) = view {
            page.apply(view, cx);
        }
        page
    }

    /// Stream the engine's view (once an engine is attached), reconnecting
    /// with backoff if the stream drops. A replaced engine (an update or a
    /// crash restarts it) is watched afresh: the old connection is closed for
    /// good and would only ever fail.
    fn watch(&mut self, cx: &mut Context<Self>) {
        let engine = self.state.read(cx).engine().cloned();
        match (&engine, &self.watched) {
            (Some(engine), Some(watched)) if engine.same_connection(watched) => return,
            (None, _) => return,
            _ => {}
        }
        self.watched = engine.clone();
        self.permission_task = None;
        self.outdated = false;
        self.error = None;
        let Some(engine) = engine else {
            return;
        };
        self.watch_task = Some(cx.spawn(async move |this, cx| {
            let mut retry = 1;
            loop {
                match engine
                    .client()
                    .subscribe_checked(methods::WATCH_COMPUTER_USE, serde_json::json!({}))
                    .await
                {
                    Ok(mut stream) => {
                        while let Some(value) = stream.recv().await {
                            retry = 1;
                            let parsed = serde_json::from_value::<ComputerUseView>(value);
                            let alive = this.update(cx, |page, cx| {
                                match parsed {
                                    Ok(view) => page.apply(view, cx),
                                    Err(error) => {
                                        page.error = Some(crate::user_error::describe(
                                            "read the Computer Use status",
                                            &error,
                                        ))
                                    }
                                }
                                cx.notify();
                            });
                            if alive.is_err() {
                                return;
                            }
                        }
                    }
                    Err(error) => {
                        // An engine that predates Computer Use will not
                        // learn it by being asked again.
                        let outdated = matches!(error, RpcError::UnknownMethod(_));
                        let alive = this.update(cx, |page, cx| {
                            page.fail("read the Computer Use status", &error);
                            cx.notify();
                        });
                        if alive.is_err() || outdated {
                            return;
                        }
                    }
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(retry))
                    .await;
                retry = (retry * 2).min(15);
            }
        }));
    }

    fn apply(&mut self, view: ComputerUseView, cx: &mut Context<Self>) {
        let frame_id = view.frame.as_ref().map(|f| f.id);
        if self.image.as_ref().map(|(id, _)| *id) != frame_id {
            let decoded = view.frame.as_ref().and_then(|frame| {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(&frame.png)
                    .ok()?;
                Some((
                    frame.id,
                    Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes)),
                ))
            });
            if let Some((_, old)) = std::mem::replace(&mut self.image, decoded) {
                // Frames replace each other every action: free the old tiles.
                cx.defer(move |cx| gpui::ImageSource::Image(old).evict(None, cx));
            }
        }
        self.error = None;
        self.outdated = false;
        let missing = view.permissions.iter().any(|p| !p.granted);
        self.view = Some(view);
        if !missing {
            self.permission_task = None;
        } else if self.permission_task.is_none() {
            self.poll_permissions(cx);
        }
    }

    /// Ask the engine to re-read the OS permissions until all are granted;
    /// the change arrives through the watch stream.
    fn poll_permissions(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        self.permission_task = Some(cx.spawn(async move |_, cx| {
            loop {
                cx.background_executor().timer(PERMISSION_POLL).await;
                if engine
                    .client()
                    .call(methods::COMPUTER_USE_STATUS, serde_json::json!({}))
                    .await
                    .is_err()
                {
                    return;
                }
            }
        }));
    }

    fn render_permission(
        &self,
        theme: &Theme,
        permission: Permission,
        first: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let accent = theme.accent;
        let kind = permission.kind;
        let (title, detail) = match kind {
            PermissionKind::ScreenRecording => ("Screen Recording", "Lets agents see the screen."),
            PermissionKind::Accessibility => (
                "Accessibility",
                "Lets agents click, type and scroll. Without it macOS drops their input.",
            ),
        };
        let mut control = div().flex().items_center().gap(px(10.0));
        if permission.granted {
            control = control.child(widgets::badge(theme, "Allowed"));
        } else {
            control = control.child(widgets::badge(theme, "Not allowed")).child(
                widgets::ghost_action(theme)
                    .id(match kind {
                        PermissionKind::ScreenRecording => "computer-use-screen-recording",
                        PermissionKind::Accessibility => "computer-use-accessibility",
                    })
                    .role(gpui::Role::Button)
                    .aria_label("Open System Settings")
                    .tab_index(0)
                    .focus_visible(move |s| s.border_2().border_color(accent))
                    .cursor_pointer()
                    .child("Open System Settings")
                    .on_click(cx.listener(move |_, _, _, cx| cx.open_url(kind.settings_url()))),
            );
        }
        widgets::card_row(theme, first)
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(widgets::row_title(theme, title))
                    .child(description(theme, detail)),
            )
            .child(control)
            .into_any_element()
    }

    fn fail(&mut self, action: &str, error: &RpcError) {
        self.outdated = matches!(error, RpcError::UnknownMethod(_));
        self.error = Some(if self.outdated {
            OUTDATED_ENGINE.to_string()
        } else {
            crate::user_error::rpc(action, error)
        });
    }

    fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        self.pending = Some(enabled);
        self.error = None;
        if enabled {
            crate::computer_use_feed::start(cx);
        }
        cx.notify();
        self.toggle_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(
                    methods::SET_COMPUTER_USE_ENABLED,
                    serde_json::json!({ "enabled": enabled }),
                )
                .await;
            this.update(cx, |page, cx| {
                page.pending = None;
                if let Err(error) = result {
                    page.fail("change Computer Use", &error);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn set_personal_data(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        self.personal_pending = Some(enabled);
        self.error = None;
        cx.notify();
        self.toggle_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(
                    methods::SET_COMPUTER_USE_PERSONAL_DATA,
                    serde_json::json!({ "enabled": enabled }),
                )
                .await;
            this.update(cx, |page, cx| {
                page.personal_pending = None;
                if let Err(error) = result {
                    page.fail("change Computer Use", &error);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn set_clipboard_secrets(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        self.secrets_pending = Some(enabled);
        self.error = None;
        cx.notify();
        self.toggle_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(
                    methods::SET_COMPUTER_USE_CLIPBOARD_SECRETS,
                    serde_json::json!({ "enabled": enabled }),
                )
                .await;
            this.update(cx, |page, cx| {
                page.secrets_pending = None;
                if let Err(error) = result {
                    page.fail("change Computer Use", &error);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn set_hidden_desktop(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        self.hidden_pending = Some(enabled);
        self.error = None;
        cx.notify();
        self.hidden_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(
                    methods::SET_COMPUTER_USE_HIDDEN_DESKTOP,
                    serde_json::json!({ "enabled": enabled }),
                )
                .await;
            this.update(cx, |page, cx| {
                page.hidden_pending = None;
                if let Err(error) = result {
                    page.fail("change the hidden desktop", &error);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn render_hidden_desktop(
        &self,
        theme: &Theme,
        chosen: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let on = self.hidden_pending.unwrap_or(chosen);
        let accent = theme.accent;
        widgets::card_row(theme, false)
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(widgets::row_title(theme, "Hidden desktop"))
                            .child(widgets::badge(theme, "Experimental")),
                    )
                    .child(description(
                        theme,
                        "Agents open apps on a desktop of their own that you don’t see, so \
                         nothing appears over your work. You can watch in the side pane. Apps \
                         you already have open are used where they are. If an app won’t open for \
                         you, an agent may have it open there: turn this off to close everything \
                         on it. Unsaved work there is lost.",
                    )),
            )
            .child(
                widgets::toggle_switch(theme, on, "computer-use-hidden-desktop")
                    .id("computer-use-hidden-desktop-toggle")
                    .cursor_pointer()
                    .tab_index(0)
                    .role(gpui::Role::Switch)
                    .aria_label("Open agents’ apps on a hidden desktop")
                    .aria_toggled(if on {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .focus_visible(move |s| s.border_2().border_color(accent).opacity(1.0))
                    .on_click(cx.listener(move |page, _, _, cx| page.set_hidden_desktop(!on, cx))),
            )
            .into_any_element()
    }

    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
    }

    fn render_viewport(&self, theme: &Theme) -> AnyElement {
        let view = self.view.as_ref();
        let caption = match view.and_then(|v| v.frame.as_ref()) {
            Some(frame) => match frame.kind {
                FrameKind::Screen => {
                    format!("Screenshot {} · {}×{}", frame.id, frame.width, frame.height)
                }
                FrameKind::Zoom => format!("Zoom {} · {}×{}", frame.id, frame.width, frame.height),
                FrameKind::App => format!("App window · {}×{}", frame.width, frame.height),
            },
            None => "Nothing captured yet. The first image appears when an agent looks.".into(),
        };
        let screen = match &self.image {
            Some((_, image)) => img(image.clone())
                .w_full()
                .h(px(VIEWPORT_HEIGHT))
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            None => div()
                .w_full()
                .h(px(VIEWPORT_HEIGHT))
                .flex()
                .items_center()
                .justify_center()
                .text_size(crate::typography::ui_rems(12.0))
                .text_color(theme.text_muted)
                .child(SharedString::from(caption.clone()))
                .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .p(px(12.0))
            .child(
                div()
                    .rounded(px(8.0))
                    .overflow_hidden()
                    .bg(theme.wash(0.06))
                    .child(screen),
            )
            .child(
                div()
                    .text_size(crate::typography::ui_rems(12.0))
                    .line_height(crate::typography::ui_rems(16.0))
                    .text_color(theme.text_muted)
                    .child(SharedString::from(caption)),
            )
            .into_any_element()
    }
}

impl popover::ScrollRailHost for ComputerUsePage {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.scroll.rail_scroll()
    }
}

fn description(theme: &Theme, text: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(crate::typography::ui_rems(12.0))
        .line_height(crate::typography::ui_rems(16.0))
        .text_color(theme.text_muted)
        .child(text.into())
}

impl Render for ComputerUsePage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).for_settings_surface();
        let view = self.view.clone().unwrap_or_default();
        let supported = view.supported;
        let enabled = self.pending.unwrap_or(view.enabled);
        let control: AnyElement = if self.outdated {
            widgets::badge(&theme, "Restart engine").into_any_element()
        } else if !supported && self.view.is_some() {
            widgets::badge(&theme, "Not in this build").into_any_element()
        } else {
            let accent = theme.accent;
            widgets::toggle_switch(&theme, enabled, "computer-use-enabled")
                .id("computer-use-enabled-toggle")
                .cursor_pointer()
                .tab_index(0)
                .role(gpui::Role::Switch)
                .aria_label("Let agents use this computer")
                .aria_toggled(if enabled {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .focus_visible(move |s| s.border_2().border_color(accent).opacity(1.0))
                .on_click(cx.listener(move |page, _, _, cx| page.set_enabled(!enabled, cx)))
                .into_any_element()
        };
        let status = match (&view.owner, view.busy) {
            (Some(owner), true) => format!("Working for {owner}"),
            (Some(owner), false) => format!("Held by {owner}"),
            (None, _) => "Waiting for an agent".into(),
        };
        let mut card = widgets::section_card(&theme).child(
            widgets::card_row(&theme, true)
                .child(
                    div()
                        .flex_1()
                        .min_w(px(160.0))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(widgets::row_title(&theme, "Let agents use this computer"))
                        .child(description(
                            &theme,
                            "Agents can see and use your apps, one action at a time, mostly in \
                             the background. Some steps take over your pointer. Off until you \
                             turn it on, then it stays on through restarts and updates until \
                             you turn it off. Turn it off to stop an agent mid-action.",
                        )),
                )
                .child(control),
        );
        if view.enabled {
            if let Some(chosen) = view.hidden_desktop {
                card = card.child(self.render_hidden_desktop(&theme, chosen, cx));
            }
            let personal = self.personal_pending.unwrap_or(view.personal_data);
            let accent = theme.accent;
            card = card.child(
                widgets::card_row(&theme, false)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.0))
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(widgets::row_title(&theme, "Clipboard and notifications"))
                            .child(description(
                                &theme,
                                "Agents can read and change the clipboard, and read and answer \
                                 notifications. These can hold sign-in codes and private \
                                 messages. Off until you turn it on, and off again when Computer \
                                 Use goes off or Halterio restarts.",
                            )),
                    )
                    .child(
                        widgets::toggle_switch(&theme, personal, "computer-use-personal-data")
                            .id("computer-use-personal-data-toggle")
                            .cursor_pointer()
                            .tab_index(0)
                            .role(gpui::Role::Switch)
                            .aria_label("Let agents use the clipboard and notifications")
                            .aria_toggled(if personal {
                                gpui::Toggled::True
                            } else {
                                gpui::Toggled::False
                            })
                            .focus_visible(move |s| s.border_2().border_color(accent).opacity(1.0))
                            .on_click(cx.listener(move |page, _, _, cx| {
                                page.set_personal_data(!personal, cx)
                            })),
                    ),
            );
            if view.personal_data && cfg!(target_os = "macos") {
                let secrets = self.secrets_pending.unwrap_or(view.clipboard_secrets);
                card = card.child(
                    widgets::card_row(&theme, false)
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(160.0))
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(widgets::row_title(&theme, "Copied passwords"))
                                .child(description(
                                    &theme,
                                    "Agents can also read a password you copied from a password \
                                     manager. It goes to the agent’s model and stays in the chat. \
                                     Off until you turn it on, and off again when Clipboard and \
                                     notifications goes off.",
                                )),
                        )
                        .child(
                            widgets::toggle_switch(
                                &theme,
                                secrets,
                                "computer-use-clipboard-secrets",
                            )
                            .id("computer-use-clipboard-secrets-toggle")
                            .cursor_pointer()
                            .tab_index(0)
                            .role(gpui::Role::Switch)
                            .aria_label("Let agents read copied passwords")
                            .aria_toggled(if secrets {
                                gpui::Toggled::True
                            } else {
                                gpui::Toggled::False
                            })
                            .focus_visible(move |s| s.border_2().border_color(accent).opacity(1.0))
                            .on_click(cx.listener(
                                move |page, _, _, cx| page.set_clipboard_secrets(!secrets, cx),
                            )),
                        ),
                );
            }
            card = card.child(
                widgets::card_row(&theme, false)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.0))
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(widgets::row_title(&theme, status))
                            .children(view.last_action.clone().map(|action| {
                                description(&theme, format!("Last action: {action}"))
                            }))
                            .children(view.last_note.clone().map(|note| description(&theme, note))),
                    )
                    .child(if view.busy {
                        widgets::badge_active(&theme, "Active")
                    } else {
                        widgets::badge(&theme, "Idle")
                    }),
            );
        }
        let error = self.error.clone().map(|error| {
            div()
                .mt(px(12.0))
                .px(px(4.0))
                .child(description(&theme, error))
        });

        let mut column = widgets::page_column()
            .child(widgets::page_header(&theme, "Computer Use", None))
            .child(card)
            .children(error);
        if !view.permissions.is_empty() {
            let mut permissions = widgets::section_card(&theme).mt(px(0.0));
            for (index, permission) in view.permissions.iter().enumerate() {
                permissions =
                    permissions.child(self.render_permission(&theme, *permission, index == 0, cx));
            }
            column = column.child(widgets::section(&theme, "macOS permissions", permissions));
        }
        if view.enabled {
            column = column.child(widgets::section(
                &theme,
                "Viewport",
                widgets::section_card(&theme)
                    .mt(px(0.0))
                    .child(self.render_viewport(&theme)),
            ));
        }

        let scrollbar = popover::rail(self, "computer-use-page-scrollbar", &theme, cx);
        div()
            .id("computer-use-page-host")
            .relative()
            .size_full()
            .on_hover(cx.listener(Self::on_scroll_hovered))
            .child(
                crate::edge_fade::edge_faded(
                    16.0,
                    true,
                    true,
                    div()
                        .id("computer-use-page")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll.scroll)
                        .child(column),
                )
                .fade_overflow_y(&self.scroll.scroll),
            )
            .children(scrollbar)
    }
}
