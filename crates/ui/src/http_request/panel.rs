//! The Request tab's view: method, address, headers and body; Send; the
//! response (status, time, size, headers, body); the session's recent
//! requests; and "Add to chat".

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, EventEmitter, FocusHandle,
    Focusable, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, prelude::*, px,
};
use halterio_editor::input::{
    Input, InputEditorStyle, InputEvent, InputState, Textarea, TextareaState,
};

use super::model::{self, RequestHistory, RequestSpec, ResponseSummary};
use crate::icons::{self, icon};
use crate::settings::widgets::{self, ActionTone};
use crate::theme::Theme;

/// The response body shows at most this many lines, each at most
/// [`SHOWN_LINE_CHARS`] characters; Copy takes all of it.
const SHOWN_LINES: usize = 1_000;
const SHOWN_LINE_CHARS: usize = 400;

/// What the tab tells the shell.
pub enum RequestPanelEvent {
    /// The title or the spinner changed.
    Changed,
    /// Stage this on the session's composer: a card labeled `label` holding
    /// `text` (already redacted).
    AddToChat { label: String, text: String },
}

enum Phase {
    Idle,
    Sending,
    Done(Box<Exchange>),
    Failed { message: String },
}

/// A sent request and what came back.
struct Exchange {
    spec: RequestSpec,
    url: url::Url,
    response: ResponseSummary,
    /// The body as shown: pretty, cut to [`SHOWN_LINES`].
    lines: Vec<SharedString>,
    /// Lines the view leaves out.
    hidden_lines: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResponseView {
    Body,
    Headers,
}

/// One dev server of the session, as an address chip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerChoice {
    pub label: SharedString,
    pub url: String,
}

pub struct RequestPanel {
    focus: FocusHandle,
    method: usize,
    method_select: widgets::SelectState,
    address: Entity<InputState>,
    headers: Entity<TextareaState>,
    body: Entity<TextareaState>,
    servers: Vec<ServerChoice>,
    history: Rc<RefCell<RequestHistory>>,
    show_history: bool,
    phase: Phase,
    view: ResponseView,
    /// What the form says is wrong, under it.
    form_error: Option<String>,
    generation: u64,
    _send: Option<Task<()>>,
    _previews: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<RequestPanelEvent> for RequestPanel {}

impl Focusable for RequestPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// The servers of a previews snapshot, as chips.
pub fn server_choices(snapshot: &halterio_proto::PreviewSnapshot) -> Vec<ServerChoice> {
    snapshot
        .services
        .iter()
        .map(|service| {
            let mut label = format!("localhost:{}", service.port);
            if snapshot.remote {
                label = format!("{} · {label}", service.device_name);
            }
            label.push_str(&format!(" · {}", service.name));
            ServerChoice {
                label: label.into(),
                url: format!("{}/", service.url(snapshot.proxy_port)),
            }
        })
        .collect()
}

fn body_lines(text: &str) -> (Vec<SharedString>, usize) {
    let total = text.lines().count();
    let lines = text
        .lines()
        .take(SHOWN_LINES)
        .map(|line| {
            if line.chars().count() > SHOWN_LINE_CHARS {
                let cut: String = line.chars().take(SHOWN_LINE_CHARS).collect();
                SharedString::from(format!("{cut}…"))
            } else {
                SharedString::from(line.to_string())
            }
        })
        .collect();
    (lines, total.saturating_sub(SHOWN_LINES))
}

impl RequestPanel {
    pub fn new(
        history: Rc<RefCell<RequestHistory>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let address = cx.new(|cx| InputState::new(window, cx).placeholder("localhost:3000/api/…"));
        let headers = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 8)
                .placeholder("Content-Type: application/json")
        });
        let body = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 12)
                .placeholder("{ \"name\": \"Ada\" }")
        });
        let mut subscriptions = vec![cx.subscribe_in(
            &address,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.send(window, cx);
                }
            },
        )];
        for area in [&headers, &body] {
            subscriptions.push(cx.subscribe_in(
                area,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    // ⌘↩ (Ctrl+Enter) sends from the headers or the body.
                    if let InputEvent::PressEnter {
                        secondary: true, ..
                    } = event
                    {
                        this.send(window, cx);
                    }
                },
            ));
        }
        Self {
            focus: cx.focus_handle(),
            method: 0,
            method_select: widgets::SelectState::default(),
            address,
            headers,
            body,
            servers: Vec::new(),
            history,
            show_history: false,
            phase: Phase::Idle,
            view: ResponseView::Body,
            form_error: None,
            generation: 0,
            _send: None,
            _previews: None,
            _subscriptions: subscriptions,
        }
    }

    /// Follow the session's dev servers for the address chips, while the
    /// tab is open (the browser tab's start page does the same).
    pub fn watch_previews(
        &mut self,
        handle: crate::state::EngineHandle,
        chat_id: String,
        cx: &mut Context<Self>,
    ) {
        self._previews = Some(cx.spawn(async move |this, cx| {
            loop {
                let subscription = handle
                    .client()
                    .subscribe(
                        halterio_rpc::methods::WATCH_PREVIEWS,
                        serde_json::json!({ "chatId": chat_id }),
                    )
                    .await;
                if let Ok(mut updates) = subscription {
                    while let Some(value) = updates.recv().await {
                        let Ok(snapshot) =
                            serde_json::from_value::<halterio_proto::PreviewSnapshot>(value)
                        else {
                            continue;
                        };
                        let choices = server_choices(&snapshot);
                        if this
                            .update(cx, |this, cx| this.set_servers(choices, cx))
                            .is_err()
                        {
                            return;
                        }
                    }
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
            }
        }));
    }

    /// The address chips. An empty address takes the first server.
    pub fn set_servers(&mut self, servers: Vec<ServerChoice>, cx: &mut Context<Self>) {
        if self.servers != servers {
            self.servers = servers;
            cx.notify();
        }
    }

    /// The address field, to focus when the tab opens.
    pub fn address_focus(&self, cx: &App) -> FocusHandle {
        self.address.focus_handle(cx)
    }

    /// The tab's title: the last request's method and path, else "Request".
    pub fn tab_title(&self) -> SharedString {
        match &self.phase {
            Phase::Done(exchange) => {
                format!("{} {}", exchange.spec.method, exchange.url.path()).into()
            }
            _ => "Request".into(),
        }
    }

    pub fn busy(&self) -> bool {
        matches!(self.phase, Phase::Sending)
    }

    fn spec(&self, cx: &App) -> RequestSpec {
        RequestSpec {
            method: model::METHODS[self.method].to_string(),
            url: self.address.read(cx).value().to_string(),
            headers: self.headers.read(cx).value().to_string(),
            body: self.body.read(cx).value().to_string(),
        }
    }

    /// Fill the form with `spec` (a history row, a redirect).
    pub fn load(&mut self, spec: &RequestSpec, window: &mut Window, cx: &mut Context<Self>) {
        self.method = model::METHODS
            .iter()
            .position(|m| m.eq_ignore_ascii_case(spec.method.trim()))
            .unwrap_or(0);
        self.address.update(cx, |input, cx| {
            input.set_value(spec.url.clone(), window, cx)
        });
        self.headers.update(cx, |input, cx| {
            input.set_value(spec.headers.clone(), window, cx)
        });
        self.body.update(cx, |input, cx| {
            input.set_value(spec.body.clone(), window, cx)
        });
        self.form_error = None;
        cx.notify();
    }

    fn sends_body(&self) -> bool {
        !matches!(model::METHODS[self.method], "GET" | "HEAD")
    }

    pub fn send(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let spec = self.spec(cx);
        let prepared = match model::prepare(&spec) {
            Ok(prepared) => prepared,
            Err(message) => {
                self.form_error = Some(message);
                cx.notify();
                return;
            }
        };
        self.form_error = None;
        self.show_history = false;
        self.phase = Phase::Sending;
        self.generation += 1;
        let generation = self.generation;
        let url = prepared.url.clone();
        let sent = gpui_tokio::Tokio::spawn(cx, super::send::send(prepared));
        self._send = Some(cx.spawn(async move |this, cx| {
            let result = match sent.await {
                Ok(result) => result,
                Err(err) => Err(super::send::SendError(crate::user_error::describe(
                    "send the request",
                    err,
                ))),
            };
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.finish(spec, url, result, cx);
            });
        }));
        cx.emit(RequestPanelEvent::Changed);
        cx.notify();
    }

    fn finish(
        &mut self,
        spec: RequestSpec,
        url: url::Url,
        result: Result<ResponseSummary, super::send::SendError>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(response) => {
                self.history
                    .borrow_mut()
                    .record(spec.clone(), Some(response.status));
                self.show(spec, url, response);
            }
            Err(err) => {
                self.history.borrow_mut().record(spec, None);
                self.phase = Phase::Failed { message: err.0 };
            }
        }
        cx.emit(RequestPanelEvent::Changed);
        cx.notify();
    }

    fn show(&mut self, spec: RequestSpec, url: url::Url, response: ResponseSummary) {
        let (lines, hidden_lines) = body_lines(&response.pretty_body());
        self.view = ResponseView::Body;
        self.phase = Phase::Done(Box::new(Exchange {
            spec,
            url,
            response,
            lines,
            hidden_lines,
        }));
    }

    /// Fixture and test hook: show `response` as the answer to `spec`.
    #[cfg(any(test, feature = "ui-fixture"))]
    pub fn fixture_show(
        &mut self,
        spec: RequestSpec,
        response: ResponseSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.load(&spec, window, cx);
        let url = model::parse_url(&spec.url).expect("a fixture address");
        self.history
            .borrow_mut()
            .record(spec.clone(), Some(response.status));
        self.show(spec, url, response);
        cx.notify();
    }

    /// Fixture hook: open the recent requests.
    #[cfg(any(test, feature = "ui-fixture"))]
    pub fn fixture_show_history(&mut self, cx: &mut Context<Self>) {
        self.show_history = true;
        cx.notify();
    }

    /// Fixture hook: the response's Headers view.
    #[cfg(any(test, feature = "ui-fixture"))]
    pub fn fixture_show_headers(&mut self, cx: &mut Context<Self>) {
        self.view = ResponseView::Headers;
        cx.notify();
    }

    /// Fixture hook: a send that failed with `message`.
    #[cfg(any(test, feature = "ui-fixture"))]
    pub fn fixture_fail(&mut self, message: &str, cx: &mut Context<Self>) {
        self.phase = Phase::Failed {
            message: message.into(),
        };
        cx.notify();
    }

    pub(crate) fn add_to_chat(&mut self, cx: &mut Context<Self>) {
        let Phase::Done(exchange) = &self.phase else {
            return;
        };
        cx.emit(RequestPanelEvent::AddToChat {
            label: model::chat_label(&exchange.spec, Some(&exchange.response)),
            text: model::chat_text(&exchange.spec, Some(&exchange.response)),
        });
    }

    fn follow_redirect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Phase::Done(exchange) = &self.phase else {
            return;
        };
        let Some(target) = exchange.response.redirect_target(&exchange.url) else {
            return;
        };
        let (spec, dropped) = model::follow_spec(
            &exchange.spec,
            exchange.response.status,
            &exchange.url,
            &target,
        );
        self.load(&spec, window, cx);
        if dropped {
            // Another site: its credentials are left out, and the user sends
            // it on purpose.
            self.form_error = Some(
                "This redirect goes to another site, so its credential headers were left out. Check the request, then send it."
                    .into(),
            );
            cx.notify();
            return;
        }
        self.send(window, cx);
    }

    // ---- rendering --------------------------------------------------------------

    fn render_form(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        // halterio-editor's inputs are unstyled: give them the theme's caret,
        // selection and placeholder colours (as the file tree's rename does),
        // following theme changes.
        let style = || InputEditorStyle {
            foreground: theme.text,
            muted_foreground: theme.text_faint,
            background: gpui::transparent_black(),
            border: theme.border,
            selection: theme.accent.opacity(0.22),
            caret: theme.caret,
            ..Default::default()
        };
        self.address
            .update(cx, |input, _| input.set_editor_style(style()));
        for area in [&self.headers, &self.body] {
            area.update(cx, |input, _| input.set_editor_style(style()));
        }
        let method = widgets::select("request-method", "Method", theme, |panel: &mut Self| {
            &mut panel.method_select
        })
        .options(
            model::METHODS
                .iter()
                .map(|m| widgets::SelectOption::new(*m)),
            self.method,
        )
        .width(96.0)
        .font_family(theme.font_mono.clone())
        .open_rightward()
        .on_select(|panel, ix, _, cx| {
            panel.method = ix;
            cx.notify();
        })
        .render(&self.method_select, cx);
        let sending = self.busy();
        let send = widgets::action_button(theme, ActionTone::Solid)
            .id("request-send")
            .debug_selector(|| "request-send".into())
            .role(gpui::Role::Button)
            .flex_none()
            .when(sending, |el| el.opacity(0.6))
            .child(if sending { "Sending…" } else { "Send" })
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.send(window, cx)));
        let field = |theme: &Theme| {
            div()
                .w_full()
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .bg(theme.wash(0.05))
                .font_family(theme.font_mono.clone())
                .text_size(crate::typography::ui_rems(12.0))
                .text_color(theme.text)
        };
        let address = field(theme)
            .flex_1()
            .min_w_0()
            .h(px(32.0))
            .flex()
            .items_center()
            .child(Input::new(&self.address));
        let mut form = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .px(px(12.0))
            .pt(px(10.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(method)
                    .child(address)
                    .child(send),
            );
        if !self.servers.is_empty() {
            form = form.child(div().w_full().flex().flex_wrap().gap(px(6.0)).children(
                self.servers.iter().enumerate().map(|(ix, server)| {
                    let url = server.url.clone();
                    div()
                        .id(("request-server", ix))
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded_full()
                        .bg(theme.wash(0.06))
                        .hover(|s| s.bg(crate::theme::wash(0.10)))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .text_size(crate::typography::ui_rems(11.0))
                        .text_color(theme.text_muted)
                        .tooltip(widgets::text_tooltip("Use this server’s address"))
                        .child(
                            icon(icons::GLOBAL)
                                .size(px(11.0))
                                .text_color(theme.text_muted),
                        )
                        .child(server.label.clone())
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            let path = model::parse_url(this.address.read(cx).value().as_ref())
                                .ok()
                                .map(|current| current.path().to_string())
                                .filter(|path| path != "/")
                                .unwrap_or_default();
                            let next = format!(
                                "{}{}",
                                url.trim_end_matches('/'),
                                if path.is_empty() { "/".into() } else { path }
                            );
                            this.address
                                .update(cx, |input, cx| input.set_value(next, window, cx));
                            cx.notify();
                        }))
                }),
            ));
        }
        form = form
            .child(widgets::field_label(theme, "Headers"))
            .child(field(theme).child(Textarea::new(&self.headers)));
        if self.sends_body() {
            form = form
                .child(widgets::field_label(theme, "Body"))
                .child(field(theme).child(Textarea::new(&self.body)));
        }
        if let Some(error) = &self.form_error {
            form = form.child(
                div()
                    .text_size(crate::typography::ui_rems(12.0))
                    .text_color(theme.danger)
                    .child(SharedString::from(error.clone())),
            );
        }
        form.into_any_element()
    }

    fn status_color(theme: &Theme, status: u16) -> gpui::Hsla {
        match status {
            200..=299 => theme.success,
            300..=399 => theme.warning,
            _ => theme.danger,
        }
    }

    fn render_response(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let muted = |text: SharedString| {
            div()
                .text_size(crate::typography::ui_rems(12.0))
                .text_color(theme.text_muted)
                .child(text)
        };
        let exchange = match &self.phase {
            Phase::Idle => {
                return muted(
                    "Send a request to see its status, headers and body here. Requests stay on this computer until you add one to the session."
                        .into(),
                )
                .px(px(12.0))
                .into_any_element();
            }
            Phase::Sending => return muted("Sending…".into()).px(px(12.0)).into_any_element(),
            Phase::Failed { message } => {
                return div()
                    .px(px(12.0))
                    .text_size(crate::typography::ui_rems(12.0))
                    .text_color(theme.danger)
                    .child(SharedString::from(message.clone()))
                    .into_any_element();
            }
            Phase::Done(exchange) => exchange,
        };
        let response = &exchange.response;
        let summary = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .text_size(crate::typography::ui_rems(12.0))
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(Self::status_color(theme, response.status))
                    .child(SharedString::from(response.status_line())),
            )
            .child(
                div()
                    .text_color(theme.text_muted)
                    .child(SharedString::from(format!(
                        "{} · {}{}",
                        model::format_elapsed(response.elapsed),
                        model::format_size(response.size),
                        response.size_note()
                    ))),
            );
        let tab = |id: &'static str, label: &'static str, view: ResponseView, selected: bool| {
            div()
                .id(id)
                .px(px(8.0))
                .py(px(2.0))
                .rounded(px(6.0))
                .cursor_pointer()
                .text_size(crate::typography::ui_rems(12.0))
                .role(gpui::Role::Tab)
                .aria_selected(selected)
                .when(selected, |el| {
                    el.bg(theme.wash(0.10)).text_color(theme.text)
                })
                .when(!selected, |el| {
                    el.text_color(theme.text_muted)
                        .hover(|s| s.bg(crate::theme::wash(0.06)))
                })
                .child(label)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.view = view;
                    cx.notify();
                }))
        };
        let headers_label: &'static str = "Headers";
        let bar = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(summary)
            .child(div().flex_1())
            .child(tab(
                "request-view-body",
                "Body",
                ResponseView::Body,
                self.view == ResponseView::Body,
            ))
            .child(tab(
                "request-view-headers",
                headers_label,
                ResponseView::Headers,
                self.view == ResponseView::Headers,
            ));
        let actions = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(2.0))
            .child(
                widgets::action_button(theme, ActionTone::Quiet)
                    .id("request-add-to-chat")
                    .debug_selector(|| "request-add-to-chat".into())
                    .role(gpui::Role::Button)
                    .tooltip(widgets::text_tooltip(
                        "Stage the request and response on the composer, without credentials",
                    ))
                    .child(
                        icon(icons::CHAT_ROUND_LINE)
                            .size(px(13.0))
                            .text_color(theme.text_muted),
                    )
                    .child("Add to session")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.add_to_chat(cx))),
            )
            .child(
                widgets::action_button(theme, ActionTone::Quiet)
                    .id("request-copy-body")
                    .role(gpui::Role::Button)
                    .child(
                        icon(icons::COPY)
                            .size(px(13.0))
                            .text_color(theme.text_muted),
                    )
                    .child("Copy body")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        if let Phase::Done(exchange) = &this.phase {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                exchange.response.raw_body(),
                            ));
                        }
                    })),
            );
        let redirect = response.redirect_target(&exchange.url).map(|target| {
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .bg(theme.warning.opacity(0.08))
                .text_size(crate::typography::ui_rems(12.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.text)
                        .child(SharedString::from(format!(
                            "Redirects to {}",
                            model::redact_url(&target)
                        ))),
                )
                .child(
                    widgets::action_button(theme, ActionTone::Filled)
                        .id("request-follow-redirect")
                        .role(gpui::Role::Button)
                        .child("Follow")
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.follow_redirect(window, cx)
                        })),
                )
        });
        let content = match self.view {
            ResponseView::Body if exchange.lines.is_empty() => {
                muted("The response has no body.".into()).into_any_element()
            }
            ResponseView::Body => div()
                .w_full()
                .flex()
                .flex_col()
                .font_family(theme.font_mono.clone())
                .text_size(crate::typography::ui_rems(12.0))
                .text_color(theme.text)
                .children(
                    exchange
                        .lines
                        .iter()
                        .map(|line| div().w_full().min_h(px(16.0)).child(line.clone())),
                )
                .when(exchange.hidden_lines > 0, |el| {
                    el.child(
                        div()
                            .pt(px(6.0))
                            .text_color(theme.text_muted)
                            .font_family(theme.font_sans.clone())
                            .child(SharedString::from(format!(
                                "{} more lines. Copy the body to see all of it.",
                                exchange.hidden_lines
                            ))),
                    )
                })
                .into_any_element(),
            ResponseView::Headers => div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .font_family(theme.font_mono.clone())
                .text_size(crate::typography::ui_rems(12.0))
                .children(response.headers.iter().map(|(name, value)| {
                    div()
                        .w_full()
                        .flex()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_none()
                                .text_color(theme.text_muted)
                                .child(SharedString::from(format!("{name}:"))),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_color(theme.text)
                                .child(SharedString::from(value.clone())),
                        )
                }))
                .into_any_element(),
        };
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .px(px(12.0))
            .child(bar)
            .children(redirect)
            .child(actions)
            .child(content)
            .into_any_element()
    }

    fn render_history(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let history = self.history.borrow();
        if history.is_empty() {
            return div()
                .px(px(12.0))
                .text_size(crate::typography::ui_rems(12.0))
                .text_color(theme.text_muted)
                .child("No requests in this session yet. Recent requests are kept until Halterio quits and are never saved.")
                .into_any_element();
        }
        let rows: Vec<AnyElement> = history
            .entries()
            .enumerate()
            .map(|(ix, entry)| {
                let path = model::parse_url(&entry.spec.url)
                    .map(|url| {
                        let host = url.host_str().unwrap_or_default().to_string();
                        let port = url.port().map(|p| format!(":{p}")).unwrap_or_default();
                        format!("{host}{port}{}", url.path())
                    })
                    .unwrap_or_else(|_| entry.spec.url.clone());
                let status: SharedString = entry
                    .status
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "Failed".into())
                    .into();
                let color = entry
                    .status
                    .map(|s| Self::status_color(theme, s))
                    .unwrap_or(theme.danger);
                div()
                    .id(("request-history", ix))
                    .w_full()
                    .px(px(8.0))
                    .py(px(5.0))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(crate::theme::wash(0.06)))
                    .text_size(crate::typography::ui_rems(12.0))
                    .child(
                        div()
                            .w(px(56.0))
                            .flex_none()
                            .font_family(theme.font_mono.clone())
                            .text_color(theme.text_muted)
                            .child(SharedString::from(entry.spec.method.clone())),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.text)
                            .child(SharedString::from(path)),
                    )
                    .child(div().flex_none().text_color(color).child(status))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        let Some(spec) = this.history.borrow().get(ix).map(|e| e.spec.clone())
                        else {
                            return;
                        };
                        this.show_history = false;
                        this.load(&spec, window, cx);
                    }))
                    .into_any_element()
            })
            .collect();
        div()
            .w_full()
            .px(px(8.0))
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(4.0))
                    .pb(px(4.0))
                    .child(widgets::field_label(theme, "Recent requests")),
            )
            .children(rows)
            .into_any_element()
    }
}

impl Render for RequestPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        let history_open = self.show_history;
        let toolbar = crate::surface_chrome::toolbar(&theme)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::typography::ui_rems(12.0))
                    .text_color(theme.text_muted)
                    .child("HTTP request"),
            )
            .child(
                div()
                    .id("request-history-toggle")
                    .debug_selector(|| "request-history-toggle".into())
                    .size(px(crate::surface_chrome::CONTROL_SIZE))
                    .flex_none()
                    .rounded(px(crate::surface_chrome::CONTROL_RADIUS))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .role(gpui::Role::Button)
                    .aria_label("Recent requests")
                    .aria_expanded(history_open)
                    .tooltip(widgets::text_tooltip("Recent requests"))
                    .when(history_open, |el| el.bg(theme.wash(0.10)))
                    .hover(|s| s.bg(crate::theme::wash(0.10)))
                    .child(
                        icon(icons::CLOCK_CIRCLE)
                            .size(px(crate::surface_chrome::ICON_SIZE))
                            .text_color(if history_open {
                                theme.text
                            } else {
                                theme.text_muted
                            }),
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.show_history = !this.show_history;
                        cx.notify();
                    })),
            );
        let form = self.render_form(&theme, cx);
        let lower = if self.show_history {
            self.render_history(&theme, cx)
        } else {
            self.render_response(&theme, cx)
        };
        div()
            .id("request-panel")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .child(toolbar)
            .child(
                div()
                    .id("request-panel-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .pb(px(16.0))
                    .child(form)
                    .child(div().mx(px(12.0)).h(px(1.0)).bg(theme.border))
                    .child(lower),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers_become_address_chips() {
        let service = |id: &str, name: &str, port: u16| halterio_proto::PreviewService {
            id: id.into(),
            project_id: "p".into(),
            project_name: "fieldnotes".into(),
            project_cwd: "/f".into(),
            device_id: "d".into(),
            device_name: "Studio".into(),
            hostname: format!("{id}.fieldnotes.localhost"),
            name: name.into(),
            port,
            pid: 1,
            cwd: "/f".into(),
            started_at: 0,
            halterio_owned: true,
            chat_id: None,
            command: None,
        };
        let mut snapshot = halterio_proto::PreviewSnapshot {
            services: vec![service("web", "Vite", 5173), service("api", "Node", 3000)],
            proxy_port: 7331,
            ..Default::default()
        };
        let chips = server_choices(&snapshot);
        assert_eq!(chips[0].label.as_ref(), "localhost:5173 · Vite");
        assert_eq!(chips[1].url, "http://api.fieldnotes.localhost:7331/");
        snapshot.remote = true;
        assert_eq!(
            server_choices(&snapshot)[0].label.as_ref(),
            "Studio · localhost:5173 · Vite"
        );
    }

    #[test]
    fn a_long_body_shows_its_start() {
        let text = (0..1500)
            .map(|n| format!("line {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let (lines, hidden) = body_lines(&text);
        assert_eq!(lines.len(), SHOWN_LINES);
        assert_eq!(hidden, 500);
        let (lines, _) = body_lines(&"x".repeat(1000));
        assert_eq!(lines[0].chars().count(), SHOWN_LINE_CHARS + 1);
    }
}
