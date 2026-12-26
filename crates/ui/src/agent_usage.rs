//! The sidebar footer's usage button: one card with the plan usage of every
//! agent signed in on this device — each provider's live account and its
//! usage meters — so limits can be checked without opening a chat. It reads
//! and writes [`AccountsSnapshotCache`] like the composer's usage ring and
//! Settings → Providers, so all three agree. "All usage" opens the full
//! page, every account in use or not ([`AgentUsageEvent::OpenUsage`], Q11);
//! "Manage accounts" hands off to Settings ([`AgentUsageEvent::ManageAccounts`]).
use std::time::{Duration, Instant};

use gpui::{
    App, Context, Entity, EventEmitter, IntoElement, Render, SharedString, Subscription, Task,
    Window, div, prelude::*, px,
};
use halterio_proto::{AgentAccount, AgentAccountsSnapshot};
use halterio_rpc::methods;

use crate::icons::{self, icon};
use crate::motion;
use crate::popover;
use crate::settings::accounts::{
    self, AccountsSnapshotCache, UsageLevel, render_usage_meter, reports_usage, usage_color,
    usage_level,
};
use crate::settings::widgets;
use crate::state::AppState;
use crate::theme::Theme;

/// Forced probes hit every provider; opening the card twice in a row must
/// not ask twice.
const FORCE_MIN_INTERVAL: Duration = Duration::from_secs(30);
const BUTTON_SIZE: f32 = 28.0;
const CARD_WIDTH: f32 = 380.0;
const HOVER_KEY: &str = "agent-usage-trigger";

pub enum AgentUsageEvent {
    /// Open Settings where accounts are signed in and switched.
    ManageAccounts,
    /// Open Settings → Usage: every account, with reset times and pace.
    OpenUsage,
}

/// Live accounts of agents that report usage, in the engine's order. Pure.
pub fn usage_accounts(snapshot: &AgentAccountsSnapshot) -> Vec<&AgentAccount> {
    snapshot
        .accounts
        .iter()
        .filter(|account| account.active && reports_usage(account.harness))
        .collect()
}

/// The most-used window across every live account: the button's tint. Pure.
pub fn peak_fraction(snapshot: &AgentAccountsSnapshot) -> Option<f32> {
    usage_accounts(snapshot)
        .into_iter()
        .filter_map(crate::account_usage::used_fraction)
        .reduce(f32::max)
}

/// Fixtures without an engine paint from a seeded list.
pub fn seed(snapshot: AgentAccountsSnapshot, cx: &mut App) {
    cx.default_global::<AccountsSnapshotCache>()
        .0
        .insert(None, snapshot);
}

pub struct AgentUsage {
    state: Entity<AppState>,
    /// Once the engine's persisted list has been asked for.
    loaded: bool,
    loading: bool,
    last_forced: Option<Instant>,
    load_task: Option<Task<()>>,
    popup: popover::Popup<()>,
    _cache: Subscription,
    _state: Subscription,
}

impl EventEmitter<AgentUsageEvent> for AgentUsage {}

impl AgentUsage {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let mut popup = popover::Popup::default();
        // Capture knob, like the shell's HALTERIO_OPEN_* family.
        if std::env::var_os("HALTERIO_OPEN_USAGE").is_some() {
            popup.open(());
        }
        Self {
            // The engine connects after the shell is built: load once it does.
            _state: cx.observe(&state, |usage, _, cx| {
                if !usage.loaded {
                    cx.notify();
                }
            }),
            state,
            loaded: false,
            loading: false,
            last_forced: None,
            load_task: None,
            popup,
            _cache: cx.observe_global::<AccountsSnapshotCache>(|_, cx| cx.notify()),
        }
    }

    pub fn is_open(&self) -> bool {
        self.popup.is_open()
    }

    fn snapshot<'a>(&self, cx: &'a App) -> Option<&'a AgentAccountsSnapshot> {
        cx.try_global::<AccountsSnapshotCache>()?.0.get(&None)
    }

    /// The plain list (the engine's last known usage, no network) paints
    /// first when nothing is cached; a forced probe then replaces it.
    fn load(&mut self, force_usage: bool, cx: &mut Context<Self>) {
        if force_usage {
            if self
                .last_forced
                .is_some_and(|at| at.elapsed() < FORCE_MIN_INTERVAL)
            {
                return;
            }
            self.last_forced = Some(Instant::now());
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        self.loaded = true;
        self.loading = true;
        let paint_first = force_usage && self.snapshot(cx).is_none();
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let fetch = |force: bool| {
                let engine = engine.clone();
                async move {
                    engine
                        .client()
                        .call(
                            methods::LIST_AGENT_ACCOUNTS,
                            serde_json::json!({ "forceUsage": force }),
                        )
                        .await
                        .ok()
                        .and_then(|value| {
                            serde_json::from_value::<AgentAccountsSnapshot>(value).ok()
                        })
                }
            };
            let store = |snapshot: Option<AgentAccountsSnapshot>, cx: &mut gpui::AsyncApp| {
                this.update(cx, |_, cx| {
                    if let Some(snapshot) = snapshot {
                        cx.default_global::<AccountsSnapshotCache>()
                            .0
                            .insert(None, snapshot);
                    }
                })
                .ok();
            };
            if paint_first {
                store(fetch(false).await, cx);
            }
            store(fetch(force_usage).await, cx);
            this.update(cx, |usage, cx| {
                usage.loading = false;
                cx.notify();
            })
            .ok();
        }));
    }

    fn toggle(&mut self, cx: &mut Context<Self>) {
        if self.popup.take_press_was_open() || self.popup.is_open() {
            self.dismiss(cx);
            return;
        }
        // Opening the card is the moment someone cares: re-probe.
        self.load(true, cx);
        self.popup.open(());
        cx.notify();
    }

    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        if self.popup.begin_close() {
            popover::reap_popup(cx, |usage: &mut Self| &mut usage.popup);
        }
        cx.notify();
    }

    fn card(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = &Theme::of(cx).for_popup();
        let now = chrono::Utc::now();
        let snapshot = self.snapshot(cx);
        let rows: Vec<AgentAccount> = snapshot
            .map(|snapshot| usage_accounts(snapshot).into_iter().cloned().collect())
            .unwrap_or_default();
        let empty: Option<SharedString> = rows.is_empty().then(|| {
            if snapshot.is_none() && (self.loading || !self.loaded) {
                "Loading usage…".into()
            } else if snapshot.is_none() {
                "Usage unavailable".into()
            } else {
                "No signed-in agent reports usage".into()
            }
        });
        popover::popover_card(theme)
            .w(px(CARD_WIDTH))
            .flex()
            .flex_col()
            .child(popover::menu_heading(theme, "Agent usage"))
            .children(empty.map(|text| {
                div()
                    .px(px(8.0))
                    .py(px(6.0))
                    .text_size(crate::typography::ui_rems(12.5))
                    .text_color(theme.text_muted)
                    .child(text)
            }))
            .children(rows.iter().enumerate().map(|(ix, account)| {
                let (glyph, tint) = crate::pickers::harness_brand_icon(account.harness);
                let identity: SharedString = account
                    .email
                    .clone()
                    .or_else(|| account.display_name.clone())
                    .or_else(|| account.plan_label.clone())
                    .unwrap_or_else(|| "Signed in".into())
                    .into();
                let note = account
                    .usage_error
                    .clone()
                    .filter(|_| account.usage_windows.is_empty())
                    .unwrap_or_else(|| "No usage reported".into());
                div()
                    .id(("agent-usage-row", ix))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(8.0))
                    .py(px(6.0))
                    .child(
                        icon(glyph)
                            .size(px(15.0))
                            .flex_none()
                            .text_color(tint.unwrap_or(theme.text)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(crate::typography::ui_rems(12.5))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme.text)
                                    .child(SharedString::from(accounts::provider_name(
                                        account.harness,
                                    ))),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(crate::typography::ui_rems(11.5))
                                    .text_color(theme.text_muted)
                                    .child(identity),
                            ),
                    )
                    .child(if account.usage_windows.is_empty() {
                        div()
                            .flex_none()
                            .text_size(crate::typography::ui_rems(11.5))
                            .text_color(theme.text_muted)
                            .child(SharedString::from(note))
                            .into_any_element()
                    } else {
                        div()
                            .id(("agent-usage-meters", ix))
                            .flex_none()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .tooltip(widgets::text_tooltip(accounts::usage_resets(
                                &account.usage_windows,
                                now,
                            )))
                            .children(
                                account
                                    .usage_windows
                                    .iter()
                                    .take(2)
                                    .map(|window| render_usage_meter(window, theme)),
                            )
                            .into_any_element()
                    })
            }))
            .child(popover::menu_separator())
            .child(
                popover::menu_row(theme, false, "agent-usage-all")
                    .id("agent-usage-all")
                    .on_click(cx.listener(|usage, _, _, cx| {
                        usage.dismiss(cx);
                        cx.emit(AgentUsageEvent::OpenUsage);
                    }))
                    .child(
                        icon(icons::GAUGE)
                            .size(px(16.0))
                            .text_color(theme.text_muted),
                    )
                    .child(SharedString::from("All usage")),
            )
            .child(
                popover::menu_row(theme, false, "agent-usage-manage")
                    .id("agent-usage-manage")
                    .on_click(cx.listener(|usage, _, _, cx| {
                        usage.dismiss(cx);
                        cx.emit(AgentUsageEvent::ManageAccounts);
                    }))
                    .child(
                        icon(icons::SETTINGS_MINIMALISTIC)
                            .size(px(16.0))
                            .text_color(theme.text_muted),
                    )
                    .child(SharedString::from("Manage accounts")),
            )
    }
}

/// A footer square like the settings gear; its glyph turns amber / red once
/// any agent crosses the warning / critical threshold.
impl Render for AgentUsage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Hover fades built here repaint this view alone (motion::fade_owner).
        let _fades = crate::motion::fade_owner(cx.entity_id());
        if !self.loaded {
            self.load(false, cx);
        }
        let theme = Theme::of(cx).clone();
        let open = self.popup.get().is_some();
        let level = self
            .snapshot(cx)
            .and_then(peak_fraction)
            .map(usage_level)
            .filter(|level| *level != UsageLevel::Normal);
        let glyph = match level {
            Some(level) => usage_color(level, &theme),
            None if open => theme.text,
            None => motion::hover_blend(HOVER_KEY, theme.text_muted, theme.text),
        };
        let button = div()
            .id("agent-usage-trigger")
            .debug_selector(|| "agent-usage-trigger".into())
            .role(gpui::Role::Button)
            .aria_label("Agent usage")
            .aria_expanded(open)
            .tooltip(widgets::text_tooltip("Agent usage"))
            .tab_index(0)
            .relative()
            .size(px(BUTTON_SIZE))
            .flex_none()
            .rounded(px(8.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .bg(if open {
                theme.glass_hover()
            } else {
                motion::hover_blend(
                    HOVER_KEY,
                    theme.glass_hover().opacity(0.0),
                    theme.glass_hover(),
                )
            })
            .on_hover(motion::hover_listener(HOVER_KEY))
            .focus_visible(|s| s.border_2().border_color(theme.accent))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|usage, _, _, _| usage.popup.note_trigger_press()),
            )
            .on_click(cx.listener(|usage, _, _, cx| usage.toggle(cx)))
            .child(icon(icons::GAUGE).size(px(15.0)).text_color(glyph));
        if !open {
            return button;
        }
        let card = self
            .card(cx)
            .on_mouse_down_out(cx.listener(|usage, _, _, cx| usage.dismiss(cx)))
            .into_any_element();
        button.child(popover::anchored_menu_above_end(
            "agent-usage-menu",
            card,
            self.popup.closing_since(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::{AgentUsageWindow, HarnessId};

    fn account(harness: HarnessId, active: bool, used: &[f32]) -> AgentAccount {
        serde_json::from_value(serde_json::json!({
            "id": format!("{harness:?}-{active}"),
            "harness": harness,
            "email": null,
            "planLabel": null,
            "active": active,
            "switchable": true,
            "usageWindows": used
                .iter()
                .map(|fraction| AgentUsageWindow {
                    label: "5h".into(),
                    used_fraction: *fraction,
                    resets_at: None,
                })
                .collect::<Vec<_>>(),
        }))
        .unwrap()
    }

    #[test]
    fn lists_live_accounts_and_peaks_across_agents() {
        let snapshot = AgentAccountsSnapshot {
            project_accounts: Vec::new(),
            accounts: vec![
                account(HarnessId::ClaudeCode, true, &[0.3, 0.5]),
                account(HarnessId::Codex, false, &[0.99]),
                account(HarnessId::Codex, true, &[0.82]),
            ],
            warnings: Vec::new(),
        };
        let ids: Vec<_> = usage_accounts(&snapshot)
            .into_iter()
            .map(|account| account.id.as_str())
            .collect();
        assert_eq!(ids, ["ClaudeCode-true", "Codex-true"]);
        assert_eq!(peak_fraction(&snapshot), Some(0.82));
    }

    #[test]
    fn no_live_usage_means_no_peak() {
        let snapshot = AgentAccountsSnapshot {
            project_accounts: Vec::new(),
            accounts: vec![account(HarnessId::Codex, false, &[0.9])],
            warnings: Vec::new(),
        };
        assert!(usage_accounts(&snapshot).is_empty());
        assert_eq!(peak_fraction(&snapshot), None);
    }
}
