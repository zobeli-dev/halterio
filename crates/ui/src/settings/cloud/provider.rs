//! Settings → Cloud → Cloud provider (docs/design/cloud-providers.md §1):
//! the accounts Cloud computers and sandboxes are made in. A row per
//! provider to connect, by signing in on its page or with an API key; what
//! each connected one has in it and what is wrong with it; which one new
//! machines go to; and the person's own server, which needs no provider.
//! Every call goes through this device's engine, and the edge keeps the
//! credential: the key leaves this page once and is never shown again.

use std::time::Duration;

use chrono::Utc;
use gpui::{
    AnyElement, ClipboardItem, Context, Entity, Focusable, SharedString, Task, div, prelude::*, px,
};
use halterio_proto::{
    CloudProviderConnect, CloudProviderConnection, CloudProviderFlow, CloudProviderFlowState,
    CloudProviderInfo, CloudProviderProgress, CloudProviderStatus, CloudProviderUse,
    CloudProviders,
};
use halterio_rpc::methods;

use super::{CloudPage, CloudPageEvent, action, busy_meta, external_action, noted_row, text, tile};
use crate::cloud_providers as words;
use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::popover;
use crate::settings::widgets::{self, ActionTone};
use crate::theme::Theme;

/// Installs Halterio on a Linux machine of the person's own.
const INSTALL_COMMAND: &str = "curl -fsSL https://halterio.com/install.sh | sh";

const SIGN_IN_FAILED: &str = "The sign-in didn’t finish. Try again.";
const SIGN_IN_EXPIRED: &str = "The sign-in took too long. Try again.";

/// How far connecting got.
enum Step {
    /// Sign in or paste a key.
    Choose,
    Starting,
    /// The provider's page is open in the browser.
    Waiting {
        url: String,
    },
    /// The key is on its way to be checked.
    Saving,
}

/// The form open under a provider's row.
struct Connect {
    provider: String,
    step: Step,
    /// The masked key field, for a provider that takes one.
    key: Option<Entity<ComposerInput>>,
    focus_pending: bool,
    error: Option<SharedString>,
    /// Dropping it stops the sign-in being followed.
    task: Option<Task<()>>,
    _events: Option<gpui::Subscription>,
}

#[derive(Default)]
pub(super) struct ProviderSettings {
    connect: Option<Connect>,
    /// The provider asked to be disconnected, waiting for the second click.
    disconnect: Option<String>,
    /// The edge refused that disconnect for machines this page doesn't count
    /// (one is still being made or deleted): leaving them there is the way
    /// on.
    machines_left: bool,
    /// The provider (or default) whose change is on its way.
    busy: Option<String>,
    /// The providers left to connect, once one is.
    more: bool,
    computers_select: widgets::SelectState,
    sandboxes_select: widgets::SelectState,
    copied: bool,
    load_task: Option<Task<()>>,
    call_task: Option<Task<()>>,
    copy_task: Option<Task<()>>,
}

impl ProviderSettings {
    fn connecting(&self, provider: &str) -> Option<&Connect> {
        self.connect.as_ref().filter(|c| c.provider == provider)
    }
}

impl CloudPage {
    /// Read the connections afresh. An edge without them answers "not
    /// available", which hides the section.
    pub(super) fn load_providers(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        self.providers.load_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call_as::<CloudProviders>(methods::CLOUD_PROVIDERS, serde_json::json!({}))
                .await;
            this.update(cx, |page, cx| match result {
                Ok(list) => page
                    .state
                    .update(cx, |state, cx| state.set_cloud_providers(list, cx)),
                // An engine without the call has no section to fill.
                Err(halterio_rpc::RpcError::UnknownMethod(_)) => {}
                Err(error) => {
                    page.error =
                        Some(crate::user_error::rpc("read your cloud providers", &error).into());
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// A connection changed: everything that depends on having one is read
    /// again (Cloud itself, its computers, its sandboxes).
    fn providers_changed(&mut self, list: CloudProviders, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            state.set_cloud_providers(list, cx);
            state.cloud_computers_read_at = None;
        });
        self.load_status(cx);
        self.load_computers(cx);
        self.load_sandboxes(cx);
        cx.notify();
    }

    fn provider_label(&self, id: &str, cx: &gpui::App) -> String {
        self.state.read(cx).cloud_provider_name(id)
    }

    // ---- connecting ----

    fn open_connect(&mut self, provider: String, cx: &mut Context<Self>) {
        let info = self
            .state
            .read(cx)
            .cloud_providers()
            .and_then(|list| list.provider(&provider))
            .cloned();
        let Some(info) = info else {
            return;
        };
        let (key, events) = if info.connects_by(CloudProviderConnect::Key) {
            let placeholder = info
                .key_placeholder
                .clone()
                .unwrap_or_else(|| "API key".into());
            let input = cx.new(|cx| {
                ComposerInput::new(placeholder, cx)
                    .with_single_line()
                    .with_masked()
            });
            let events = cx.subscribe(&input, |this: &mut Self, _, event, cx| {
                if matches!(event, ComposerInputEvent::Submitted) {
                    this.save_key(cx);
                }
            });
            (Some(input), Some(events))
        } else {
            (None, None)
        };
        self.ask_disconnect(None);
        self.providers.connect = Some(Connect {
            provider,
            step: Step::Choose,
            // The field takes the cursor only where it is the one way in.
            focus_pending: key.is_some() && !info.connects_by(CloudProviderConnect::Browser),
            key,
            error: None,
            task: None,
            _events: events,
        });
        cx.notify();
    }

    /// Escape and Cancel: close whatever is open. Returns whether anything
    /// was.
    pub(crate) fn dismiss_on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.providers.connect.take().is_some() || self.providers.disconnect.is_some();
        self.ask_disconnect(None);
        if open {
            cx.notify();
        }
        open
    }

    /// Ask before disconnecting `provider`; `None` closes the question.
    fn ask_disconnect(&mut self, provider: Option<String>) {
        self.providers.disconnect = provider;
        self.providers.machines_left = false;
    }

    fn connect_failed(&mut self, provider: &str, message: String, cx: &mut Context<Self>) {
        if let Some(connect) = self
            .providers
            .connect
            .as_mut()
            .filter(|c| c.provider == provider)
        {
            connect.step = Step::Choose;
            connect.error = Some(message.into());
        }
        cx.notify();
    }

    fn connected(&mut self, provider: &str, list: CloudProviders, cx: &mut Context<Self>) {
        self.providers.connect = None;
        self.providers.more = false;
        let name = words::provider_name(Some(&list), provider);
        crate::toast::success(cx, format!("{name} is connected"));
        self.providers_changed(list, cx);
    }

    /// Sign in on the provider's own page, then ask the edge how it went
    /// until it answers. Closing the form (or the page) stops the asking.
    fn start_sign_in(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        let Some(connect) = self.providers.connect.as_mut() else {
            return;
        };
        connect.step = Step::Starting;
        connect.error = None;
        let provider = connect.provider.clone();
        connect.task = Some(cx.spawn(async move |this, cx| {
            let outcome = async {
                let flow = engine
                    .client()
                    .call_as::<CloudProviderFlow>(
                        methods::CLOUD_PROVIDER_CONNECT_START,
                        serde_json::json!({ "provider": provider }),
                    )
                    .await
                    .map_err(|error| crate::user_error::rpc("start the sign-in", &error))?;
                this.update(cx, |page, cx| {
                    if let Some(connect) = page.providers.connect.as_mut() {
                        connect.step = Step::Waiting {
                            url: flow.url.clone(),
                        };
                    }
                    crate::settings::accounts::open_login_url(&flow.url, cx);
                    cx.notify();
                })
                .ok();
                let every = Duration::from_secs(flow.interval_secs.max(1));
                let mut failures = 0;
                loop {
                    cx.background_executor().timer(every).await;
                    let polled = engine
                        .client()
                        .call_as::<CloudProviderProgress>(
                            methods::CLOUD_PROVIDER_CONNECT_POLL,
                            serde_json::json!({ "flowId": flow.flow_id }),
                        )
                        .await;
                    match polled {
                        Ok(progress) => match progress.state {
                            CloudProviderFlowState::Pending => failures = 0,
                            CloudProviderFlowState::Connected => break,
                            CloudProviderFlowState::Failed => {
                                return Err(progress
                                    .error
                                    .unwrap_or_else(|| SIGN_IN_FAILED.into()));
                            }
                        },
                        // The engine rides out an edge in trouble, so what
                        // it refuses is over. A dropped engine is given a
                        // moment.
                        Err(error) => {
                            failures += 1;
                            if failures >= 3 || matches!(error, halterio_rpc::RpcError::Failed(_)) {
                                return Err(crate::user_error::rpc("finish the sign-in", &error));
                            }
                        }
                    }
                    if flow.expires_at > 0 && Utc::now().timestamp_millis() > flow.expires_at {
                        return Err(SIGN_IN_EXPIRED.to_string());
                    }
                }
                engine
                    .client()
                    .call_as::<CloudProviders>(methods::CLOUD_PROVIDERS, serde_json::json!({}))
                    .await
                    .map_err(|error| crate::user_error::rpc("read your cloud providers", &error))
            }
            .await;
            this.update(cx, |page, cx| match outcome {
                Ok(list) => page.connected(&provider, list, cx),
                Err(message) => page.connect_failed(&provider, message, cx),
            })
            .ok();
        }));
        cx.notify();
    }

    fn save_key(&mut self, cx: &mut Context<Self>) {
        let Some(connect) = self.providers.connect.as_mut() else {
            return;
        };
        if matches!(connect.step, Step::Saving) {
            return;
        }
        let key = connect
            .key
            .as_ref()
            .map(|input| input.read(cx).text().trim().to_string())
            .unwrap_or_default();
        if key.is_empty() {
            connect.error = Some("Paste a key first.".into());
            cx.notify();
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        connect.step = Step::Saving;
        connect.error = None;
        let provider = connect.provider.clone();
        let params = serde_json::json!({ "provider": provider, "key": key });
        connect.task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call_as::<CloudProviders>(methods::CLOUD_PROVIDER_PUT_KEY, params)
                .await;
            this.update(cx, |page, cx| match result {
                Ok(list) => page.connected(&provider, list, cx),
                Err(error) => {
                    let message = crate::user_error::rpc("connect it", &error);
                    page.connect_failed(&provider, message, cx)
                }
            })
            .ok();
        }));
        cx.notify();
    }

    // ---- changing ----

    /// One change to the connections, whose reply is the fresh list.
    fn provider_call(
        &mut self,
        key: String,
        method: &'static str,
        params: serde_json::Value,
        what: &'static str,
        done: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.providers.busy.is_some() {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        self.providers.busy = Some(key);
        self.error = None;
        self.providers.call_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call_as::<CloudProviders>(method, params)
                .await;
            this.update(cx, |page, cx| {
                page.providers.busy = None;
                match result {
                    Ok(list) => {
                        page.ask_disconnect(None);
                        if let Some(done) = done {
                            crate::toast::success(cx, done);
                        }
                        page.providers_changed(list, cx);
                    }
                    Err(error) => {
                        page.provider_call_failed(what, &error);
                        // It may have been refused for machines made since.
                        page.load_providers(cx);
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn provider_call_failed(&mut self, what: &'static str, error: &halterio_rpc::RpcError) {
        // The open question answers this one: it now offers to leave them.
        if self.providers.disconnect.is_some()
            && halterio_proto::provider_machines_left(&error.to_string())
        {
            self.providers.machines_left = true;
            return;
        }
        self.error = Some(crate::user_error::rpc(what, error).into());
    }

    fn disconnect_provider(&mut self, provider: String, forget: bool, cx: &mut Context<Self>) {
        let done = format!("{} is disconnected", self.provider_label(&provider, cx));
        self.provider_call(
            provider.clone(),
            methods::CLOUD_PROVIDER_DISCONNECT,
            serde_json::json!({ "provider": provider, "forget": forget }),
            "disconnect it",
            Some(done),
            cx,
        );
    }

    fn set_default_provider(
        &mut self,
        what: CloudProviderUse,
        connection: String,
        cx: &mut Context<Self>,
    ) {
        let key = match what {
            CloudProviderUse::Sandboxes => "sandboxes",
            _ => "computers",
        };
        self.provider_call(
            format!("default-{key}"),
            methods::CLOUD_PROVIDER_DEFAULT,
            serde_json::json!({ "use": key, "connectionId": connection }),
            "change where new ones are made",
            None,
            cx,
        );
    }

    fn copy_install_command(&mut self, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(INSTALL_COMMAND.into()));
        self.providers.copied = true;
        self.providers.copy_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            this.update(cx, |page, cx| {
                page.providers.copied = false;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    // ---- fixtures ----

    /// Fixtures: the connect form open for `provider`, waiting on its page
    /// or refused with `error`.
    pub fn fixture_connect(
        &mut self,
        provider: &str,
        waiting: bool,
        error: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        self.open_connect(provider.into(), cx);
        self.providers.more = true;
        if let Some(connect) = self.providers.connect.as_mut() {
            connect.focus_pending = false;
            connect.error = error.map(Into::into);
            if waiting {
                connect.step = Step::Waiting {
                    url: "https://provider.example/authorize".into(),
                };
            }
        }
        cx.notify();
    }

    /// Fixtures: `provider` asked to be disconnected.
    pub fn fixture_disconnect(&mut self, provider: &str, cx: &mut Context<Self>) {
        self.ask_disconnect(Some(provider.into()));
        cx.notify();
    }

    /// Fixtures: disconnecting `provider` was refused for machines the page
    /// doesn't count.
    pub fn fixture_machines_left(&mut self, provider: &str, cx: &mut Context<Self>) {
        self.fixture_disconnect(provider, cx);
        self.provider_call_failed(
            "disconnect it",
            &halterio_rpc::RpcError::Failed(
                halterio_proto::provider_refusal(halterio_proto::PROVIDER_MACHINES_LEFT, None)
                    .unwrap_or_default(),
            ),
        );
    }

    /// Fixtures: every provider left to connect, listed.
    pub fn fixture_more_providers(&mut self, cx: &mut Context<Self>) {
        self.providers.more = true;
        cx.notify();
    }

    // ---- rendering ----

    /// The section, first on the page; `None` while the edge has no
    /// providers (an older one) or they aren't read yet.
    pub(super) fn render_providers(
        &mut self,
        theme: &Theme,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let list = self.state.read(cx).cloud_providers()?.clone();
        if let Some(connect) = self.providers.connect.as_mut()
            && std::mem::take(&mut connect.focus_pending)
            && let Some(input) = &connect.key
        {
            window.focus(&input.focus_handle(cx), cx);
        }
        let mut card = widgets::section_card(theme).mt_0();
        let mut first = true;
        for connection in &list.connections {
            card = card.child(self.render_connection(&list, connection, first, theme, cx));
            first = false;
            if self.providers.disconnect.as_deref() == Some(connection.provider.as_str()) {
                card = card.child(self.render_disconnect(connection, theme, cx));
            }
            if let Some(info) = list.provider(&connection.provider) {
                card = card.children(self.render_connect(info, theme, cx));
            }
        }
        for what in [CloudProviderUse::Computers, CloudProviderUse::Sandboxes] {
            card = card.children(self.render_default(&list, what, theme, cx));
        }
        let left: Vec<&CloudProviderInfo> = list
            .providers
            .iter()
            .filter(|info| list.connection(&info.id).is_none())
            .collect();
        let any = !list.connections.is_empty();
        if any && !left.is_empty() {
            card = card.child(self.render_more(theme, cx));
        }
        if !any || self.providers.more {
            for info in left {
                card = card.child(self.render_offer(info, first, theme, cx));
                first = false;
                card = card.children(self.render_connect(info, theme, cx));
            }
        }
        card = card.child(self.render_own_server(first, theme, cx));
        Some(widgets::section(theme, "Cloud provider", card).into_any_element())
    }

    /// A provider that isn't connected: what it is, and Connect.
    fn render_offer(
        &self,
        info: &CloudProviderInfo,
        first: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut meta = vec![text(theme.text_muted, words::uses_text(info))];
        if let Some(cost) = &info.cost_note {
            meta.push(text(theme.text_muted, cost.clone()));
        }
        let open = self.providers.connecting(&info.id).is_some();
        let id = info.id.clone();
        let connect = action(
            theme,
            SharedString::from(format!("cloud-provider-connect-{id}")),
            ActionTone::Filled,
            "Connect",
            !open,
        )
        .debug_selector({
            let id = id.clone();
            move || format!("cloud-provider-connect-{id}")
        })
        .aria_label(format!("Connect {}", info.name))
        .when(!open, |el| {
            el.on_click(cx.listener(move |this, _, _, cx| this.open_connect(id.clone(), cx)))
        })
        .into_any_element();
        noted_row(
            theme,
            first,
            Some(tile(theme, crate::icons::CLOUD, None)),
            &info.name,
            (!info.about.is_empty())
                .then(|| text(theme.text_muted, info.about.clone()))
                .into_iter()
                .collect(),
            Some(widgets::meta_line(theme, meta).mt_0().into_any_element()),
            vec![connect],
        )
        .into_any_element()
    }

    /// The person's account at a provider.
    fn render_connection(
        &self,
        list: &CloudProviders,
        connection: &CloudProviderConnection,
        first: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = connection.provider.clone();
        let name = words::provider_name(Some(list), &id);
        let problem = words::connection_problem(connection, &name);
        let billing = list.provider(&id).and_then(|info| info.billing_url.clone());
        let busy = self.providers.busy.as_deref() == Some(id.as_str());
        let mut meta: Vec<AnyElement> = Vec::new();
        if busy {
            meta.push(busy_meta(
                theme,
                "cloud-provider-busy",
                "Disconnecting\u{2026}",
            ));
        } else {
            meta.push(match &problem {
                None => text(theme.text_muted, "Connected"),
                Some(problem) if problem.reconnect => {
                    text(theme.warning_muted.opacity(0.9), "Needs reconnect")
                }
                Some(_) => text(
                    theme.warning_muted.opacity(0.9),
                    "Can\u{2019}t start machines",
                ),
            });
        }
        if let Some(account) = &connection.account {
            meta.push(text(theme.text_muted, account.clone()));
        }
        meta.push(text(
            theme.text_muted,
            words::machines_text(connection.computers, connection.sandboxes)
                .unwrap_or_else(|| "Nothing in it yet".into()),
        ));
        let refused = problem.as_ref().is_some_and(|p| !p.reconnect);
        let mut actions: Vec<AnyElement> = Vec::new();
        if let Some(url) = billing {
            let label = format!("{} billing page", words::of_name(&name));
            if refused {
                // What the provider said is about its own bill: the way on.
                actions.push(
                    external_action(
                        theme,
                        SharedString::from(format!("cloud-provider-billing-{id}")),
                        label,
                    )
                    .on_click(cx.listener(move |_, _, _, cx| {
                        crate::settings::accounts::open_login_url(&url, cx)
                    }))
                    .into_any_element(),
                );
            } else {
                meta.push(
                    widgets::text_link(theme, label)
                        .id(SharedString::from(format!("cloud-provider-billing-{id}")))
                        .tab_index(0)
                        .role(gpui::Role::Link)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            crate::settings::accounts::open_login_url(&url, cx)
                        }))
                        .into_any_element(),
                );
            }
        }
        if let Some(url) = list
            .provider(&id)
            .and_then(|info| info.agents_url.clone())
            .filter(|_| !refused)
        {
            meta.push(
                widgets::text_link(theme, format!("{} agents page", words::of_name(&name)))
                    .id(SharedString::from(format!("cloud-provider-agents-{id}")))
                    .tab_index(0)
                    .role(gpui::Role::Link)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        crate::settings::accounts::open_login_url(&url, cx)
                    }))
                    .into_any_element(),
            );
        }
        let idle = self.providers.busy.is_none();
        let offered = list.provider(&id).is_some();
        if connection.status == CloudProviderStatus::NeedsReconnect && offered {
            let open = self.providers.connecting(&id).is_some();
            let target = id.clone();
            actions.push(
                action(
                    theme,
                    SharedString::from(format!("cloud-provider-reconnect-{id}")),
                    ActionTone::Filled,
                    "Reconnect",
                    idle && !open,
                )
                .when(idle && !open, |el| {
                    el.on_click(
                        cx.listener(move |this, _, _, cx| this.open_connect(target.clone(), cx)),
                    )
                })
                .into_any_element(),
            );
        }
        let asked = self.providers.disconnect.as_deref() == Some(id.as_str());
        let target = id.clone();
        actions.push(
            action(
                theme,
                SharedString::from(format!("cloud-provider-disconnect-{id}")),
                ActionTone::QuietDanger,
                "Disconnect",
                idle && !asked,
            )
            .debug_selector({
                let id = id.clone();
                move || format!("cloud-provider-disconnect-{id}")
            })
            .when(idle && !asked, |el| {
                el.on_click(cx.listener(move |this, _, _, cx| {
                    this.providers.connect = None;
                    this.ask_disconnect(Some(target.clone()));
                    cx.notify();
                }))
            })
            .into_any_element(),
        );
        noted_row(
            theme,
            first,
            Some(tile(
                theme,
                crate::icons::CLOUD,
                problem.is_none().then_some(theme.accent),
            )),
            &name,
            meta,
            problem.map(|problem| text(theme.warning_muted.opacity(0.9), problem.text)),
            actions,
        )
        .into_any_element()
    }

    /// The step before disconnecting. With machines still in the account it
    /// says what becomes of them; they can only be left there knowingly.
    fn render_disconnect(
        &self,
        connection: &CloudProviderConnection,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = connection.provider.clone();
        let name = self.provider_label(&id, cx);
        let left = words::machines_text(connection.computers, connection.sandboxes)
            .or_else(|| self.providers.machines_left.then(|| "machines".to_string()));
        let forget = left.is_some();
        let copy = match left {
            Some(left) => format!(
                "Halterio has {left} in your {name} account. Delete them first, or disconnect and leave them there: Halterio forgets them, and {name} keeps billing you for them until you delete them at {name}."
            ),
            None => format!(
                "Halterio stops using your {name} account and deletes its {}. You can connect it again.",
                words::credential_text(connection.kind)
            ),
        };
        let idle = self.providers.busy.is_none();
        let cancel = action(
            theme,
            "cloud-provider-keep",
            ActionTone::Quiet,
            "Cancel",
            idle,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.dismiss_on_escape(cx);
        }));
        let confirm = action(
            theme,
            "cloud-provider-disconnect-confirm",
            ActionTone::Danger,
            if forget {
                "Disconnect and leave them"
            } else {
                "Disconnect"
            },
            idle,
        )
        .debug_selector(move || {
            if forget {
                "cloud-provider-leave-machines"
            } else {
                "cloud-provider-disconnect-confirm"
            }
            .into()
        })
        .when(idle, |el| {
            el.on_click(
                cx.listener(move |this, _, _, cx| this.disconnect_provider(id.clone(), forget, cx)),
            )
        });
        panel()
            .child(line(theme.text, format!("Disconnect {name}?")))
            .child(line(theme.text_muted, copy))
            .child(
                div()
                    .mt(px(4.0))
                    .flex()
                    .justify_end()
                    .gap(px(8.0))
                    .child(cancel)
                    .child(confirm),
            )
            .into_any_element()
    }

    /// The form under a provider's row: what will be made and who bills for
    /// it, then the ways in.
    fn render_connect(
        &self,
        info: &CloudProviderInfo,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let connect = self.providers.connecting(&info.id)?;
        let name = info.name.as_str();
        let cancel = action(
            theme,
            "cloud-provider-cancel",
            ActionTone::Quiet,
            "Cancel",
            true,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.dismiss_on_escape(cx);
        }))
        .into_any_element();
        let mut form = panel().child(line(theme.text_muted, words::makes_text(name)));
        if let Step::Waiting { url } = &connect.step {
            let url = url.clone();
            return Some(
                form.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(200.0))
                                .text_size(crate::typography::ui_rems(12.0))
                                .text_color(theme.text)
                                .child(busy_meta(
                                    theme,
                                    "cloud-provider-waiting",
                                    format!(
                                        "Finish signing in on {} page, then come back here.",
                                        words::of_name(name)
                                    ),
                                )),
                        )
                        .child(cancel)
                        .child(
                            external_action(theme, "cloud-provider-open-again", "Open it again")
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    crate::settings::accounts::open_login_url(&url, cx)
                                })),
                        ),
                )
                .into_any_element(),
            );
        }
        let idle = matches!(connect.step, Step::Choose);
        let browser = info.connects_by(CloudProviderConnect::Browser);
        let mut cancel = Some(cancel);
        if browser {
            let starting = matches!(connect.step, Step::Starting);
            let label = if starting {
                format!("Opening {name}\u{2026}")
            } else {
                format!("Sign in to {name}")
            };
            form = form.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        action(
                            theme,
                            "cloud-provider-sign-in",
                            ActionTone::Solid,
                            label,
                            idle,
                        )
                        .debug_selector(|| "cloud-provider-sign-in".into())
                        .when(idle, |el| {
                            el.on_click(cx.listener(|this, _, _, cx| this.start_sign_in(cx)))
                        }),
                    )
                    // Next to the last way in.
                    .children(if connect.key.is_none() {
                        cancel.take()
                    } else {
                        None
                    }),
            );
        }
        if let Some(input) = &connect.key {
            if browser {
                form = form.child(line(theme.text_muted, "Or use an API key:"));
            }
            let saving = matches!(connect.step, Step::Saving);
            form = form.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.0))
                            .child(popover::dialog_field(input.clone().into_any_element())),
                    )
                    .children(cancel.take())
                    .child(
                        action(
                            theme,
                            "cloud-provider-save-key",
                            // One commit in the form: the sign-in, where there
                            // is one.
                            if browser {
                                ActionTone::Filled
                            } else {
                                ActionTone::Solid
                            },
                            if saving {
                                "Checking\u{2026}"
                            } else {
                                "Connect"
                            },
                            idle,
                        )
                        .debug_selector(|| "cloud-provider-save-key".into())
                        .when(idle, |el| {
                            el.on_click(cx.listener(|this, _, _, cx| this.save_key(cx)))
                        }),
                    ),
            );
            let link = info.key_url.clone().map(|url| {
                widgets::text_link(theme, format!("Make a key at {name}"))
                    .id("cloud-provider-key-page")
                    .tab_index(0)
                    .role(gpui::Role::Link)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        crate::settings::accounts::open_login_url(&url, cx)
                    }))
            });
            form = form.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .children(link.map(|link| div().flex().child(link)))
                    .children(
                        info.key_hint
                            .clone()
                            .map(|hint| line(theme.text_muted, hint)),
                    )
                    .child(line(
                        theme.text_muted,
                        "It’s stored encrypted, and only Halterio Cloud uses it.",
                    )),
            );
        }
        Some(
            form.children(
                connect
                    .error
                    .clone()
                    .map(|error| line(theme.danger_muted.opacity(0.9), error)),
            )
            .children(cancel.map(|cancel| div().flex().child(cancel)))
            .into_any_element(),
        )
    }

    /// Which account new ones go to: only a question with more than one that
    /// can make them.
    fn render_default(
        &self,
        list: &CloudProviders,
        what: CloudProviderUse,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let able = words::connections_for(list, what);
        if able.len() < 2 {
            return None;
        }
        let current = words::connection_for(list, what)?;
        let selected = able.iter().position(|c| c.id == current.id).unwrap_or(0);
        let ids: Vec<String> = able.iter().map(|c| c.id.clone()).collect();
        let options: Vec<widgets::SelectOption> = able
            .iter()
            .map(|c| {
                let option =
                    widgets::SelectOption::new(words::provider_name(Some(list), &c.provider));
                match &c.account {
                    Some(account) => option.detail(account.clone()),
                    None => option,
                }
            })
            .collect();
        let row = widgets::card_row(theme, false);
        let copy = div().flex_1().min_w(px(160.0));
        let (copy, select, state) = match what {
            CloudProviderUse::Sandboxes => (
                copy.child(widgets::row_title(theme, "New sandboxes")),
                widgets::select(
                    "cloud-default-sandboxes",
                    "New sandboxes",
                    theme,
                    |page: &mut Self| &mut page.providers.sandboxes_select,
                ),
                &self.providers.sandboxes_select,
            ),
            _ => (
                copy.child(widgets::row_title(theme, "New Cloud computers")),
                widgets::select(
                    "cloud-default-computers",
                    "New Cloud computers",
                    theme,
                    |page: &mut Self| &mut page.providers.computers_select,
                ),
                &self.providers.computers_select,
            ),
        };
        let select = select
            .options(options, selected)
            .width(180.0)
            .menu_width(260.0)
            .on_select(move |page, ix, _, cx| {
                if let Some(id) = ids.get(ix).filter(|_| ix != selected) {
                    page.set_default_provider(what, id.clone(), cx);
                }
            })
            .render(state, cx);
        Some(
            row.child(copy.child(widgets::meta_line(
                theme,
                vec![text(theme.text_muted, "The account they’re made in.")],
            )))
            .child(select)
            .into_any_element(),
        )
    }

    /// The way to the providers left, once one is connected.
    fn render_more(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let open = self.providers.more;
        widgets::card_row(theme, false)
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.0))
                    .child(widgets::row_title(theme, "Another cloud provider"))
                    .child(widgets::meta_line(
                        theme,
                        vec![text(
                            theme.text_muted,
                            "Several can be connected at once. A machine stays with the one that made it.",
                        )],
                    )),
            )
            .child(
                action(
                    theme,
                    "cloud-provider-more",
                    ActionTone::Quiet,
                    if open { "Hide" } else { "Show" },
                    true,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.providers.more = !this.providers.more;
                    if !this.providers.more {
                        this.providers.connect = None;
                    }
                    cx.notify();
                })),
            )
            .into_any_element()
    }

    /// Not a provider: any Linux machine is a computer once Halterio is on
    /// it and it's paired.
    fn render_own_server(&self, first: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let copied = self.providers.copied;
        widgets::card_row(theme, first)
            .child(tile(theme, crate::icons::REMOTE_SERVER, None))
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.0))
                    .child(widgets::row_title(theme, "Your own server"))
                    .child(widgets::meta_line(
                        theme,
                        vec![text(
                            theme.text_muted,
                            "Any Linux machine works as a computer: install Halterio on it, then pair it.",
                        )],
                    ))
                    .child(
                        div()
                            .mt(px(4.0))
                            .min_w_0()
                            .truncate()
                            .font_family(theme.font_mono.clone())
                            .text_size(crate::typography::ui_rems(11.0))
                            .text_color(theme.text_muted)
                            .child(INSTALL_COMMAND),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        action(
                            theme,
                            "cloud-own-server-copy",
                            ActionTone::Quiet,
                            if copied { "Copied" } else { "Copy command" },
                            true,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.copy_install_command(cx))),
                    )
                    .child(
                        action(
                            theme,
                            "cloud-own-server-pair",
                            ActionTone::Filled,
                            "Pair",
                            true,
                        )
                        .debug_selector(|| "cloud-own-server-pair".into())
                        .aria_label("Pair your own server")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(CloudPageEvent::PairServer))),
                    ),
            )
            .into_any_element()
    }
}

/// What opens under a row, inset to its text.
fn panel() -> gpui::Div {
    div()
        .mx(px(16.0))
        .pb(px(14.0))
        .pl(px(52.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
}

fn line(color: gpui::Hsla, copy: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(crate::typography::ui_rems(12.0))
        .line_height(crate::typography::ui_rems(16.0))
        .text_color(color)
        .child(copy.into())
}

#[cfg(test)]
#[path = "provider_tests.rs"]
mod tests;
