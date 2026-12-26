//! Settings → Usage (Q11, T22): every account of every agent, in use or
//! not, with each usage window's reset time and pace ("at this rate, out
//! by Thursday"). It lists this computer's accounts and those of each
//! other computer that's online, from [`AccountsSnapshotCache`] like the
//! footer card, the composer's ring and Settings → Providers, so all of
//! them agree. Opening the page re-probes this computer's usage (the
//! engine throttles probes per account).

use std::collections::HashSet;
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, Utc};
use gpui::{
    AnyElement, Context, Entity, SharedString, Subscription, Task, Window, div, prelude::*, px,
};
use halterio_proto::{AgentAccount, AgentAccountsSnapshot, AgentUsageWindow};
use halterio_rpc::methods;

use super::accounts::{
    AccountsSnapshotCache, UsageLevel, format_reset, provider_name, render_usage_meter,
    reports_usage, usage_color, usage_level,
};
use super::widgets;
use crate::icons::icon;
use crate::popover;
use crate::state::AppState;
use crate::theme::Theme;

/// Opening the page twice in a row must not probe twice.
const FORCE_MIN_INTERVAL: Duration = Duration::from_secs(30);

/// How long a usage window runs, from its label (Claude's five-hour
/// session and week, Codex's session / week / month, Cursor's billing
/// month). `None`: a window whose span isn't known has no pace.
pub fn window_span(label: &str) -> Option<chrono::Duration> {
    match label {
        "Session" => Some(chrono::Duration::hours(5)),
        "Week" => Some(chrono::Duration::days(7)),
        "Month" => Some(chrono::Duration::days(30)),
        _ => None,
    }
}

/// Where a window is heading at its current rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pace {
    /// Used up until it resets.
    Out { until: DateTime<Utc> },
    /// Runs out before it resets.
    RunsOut { at: DateTime<Utc> },
    /// Lasts until it resets.
    Lasts,
}

/// The window's pace at `now`: its use so far, spread over the time it has
/// run, carried forward. `None` when its span or reset is unknown, or too
/// little of it has run to tell (the first 5%). Pure.
pub fn pace(window: &AgentUsageWindow, now: DateTime<Utc>) -> Option<Pace> {
    let resets_at = window.resets_at?;
    if resets_at <= now {
        return None;
    }
    let used = f64::from(window.used_fraction.clamp(0.0, 1.0));
    if used >= 0.999 {
        return Some(Pace::Out { until: resets_at });
    }
    let span = window_span(&window.label)?;
    let elapsed = (now - (resets_at - span)).num_seconds() as f64;
    if elapsed < span.num_seconds() as f64 * 0.05 {
        return None;
    }
    if used <= 0.0 {
        return Some(Pace::Lasts);
    }
    let left = (1.0 - used) / (used / elapsed);
    let at = now + chrono::Duration::seconds(left.round() as i64);
    Some(if at < resets_at {
        Pace::RunsOut { at }
    } else {
        Pace::Lasts
    })
}

/// "4:30 PM" within a day, "Thursday" within a week, else "Sep 14". Pure
/// given `now`.
pub fn format_moment(at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let local = at.with_timezone(&Local);
    let hours = at.signed_duration_since(now).num_hours();
    if hours < 22 {
        local.format("%-I:%M %p").to_string()
    } else if hours < 24 * 7 {
        local.format("%A").to_string()
    } else {
        local.format("%b %-d").to_string()
    }
}

/// The pace as the page says it. Pure given `now`.
pub fn pace_text(pace: Pace, now: DateTime<Utc>) -> String {
    match pace {
        Pace::Out { until } => format!("Used up until {}", format_moment(until, now)),
        Pace::RunsOut { at } => format!("At this rate, out by {}", format_moment(at, now)),
        Pace::Lasts => "On pace to last until it resets".into(),
    }
}

/// The page's accounts: every account of an agent that reports usage, in
/// the engine's order (by agent, then creation), in use or not. Pure.
pub fn page_accounts(snapshot: &AgentAccountsSnapshot) -> Vec<&AgentAccount> {
    snapshot
        .accounts
        .iter()
        .filter(|account| reports_usage(account.harness))
        .collect()
}

pub struct UsagePage {
    state: Entity<AppState>,
    scroll: widgets::PageScroll,
    /// Devices whose list this page asked for (`None`: this one).
    requested: HashSet<Option<String>>,
    last_forced: Option<Instant>,
    loading: bool,
    tasks: Vec<Task<()>>,
    _cache: Subscription,
    _state: Subscription,
}

impl UsagePage {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        Self {
            _state: cx.observe(&state, |_, _, cx| cx.notify()),
            state,
            scroll: widgets::PageScroll::default(),
            requested: HashSet::new(),
            last_forced: None,
            loading: false,
            tasks: Vec::new(),
            _cache: cx.observe_global::<AccountsSnapshotCache>(|_, cx| cx.notify()),
        }
    }

    /// This computer, then every other one that's online, as the cache
    /// keys them, with a name for each.
    fn devices(&self, cx: &Context<Self>) -> Vec<(Option<String>, String)> {
        let state = self.state.read(cx);
        let now = Utc::now();
        let mut devices = vec![(None, "This computer".to_string())];
        let mut others: Vec<_> = state
            .provider_devices()
            .filter(|d| state.local_device_id.as_deref() != Some(d.id.as_str()))
            .filter(|d| {
                matches!(
                    state.device_presence(&d.id, now),
                    crate::cloud::Presence::Online
                )
            })
            .map(|d| (d.created_at, Some(d.id.clone()), d.name.clone()))
            .collect();
        others.sort();
        devices.extend(others.into_iter().map(|(_, id, name)| (id, name)));
        devices
    }

    /// List each device once; this computer's usage is probed again when the
    /// page opens (at most every [`FORCE_MIN_INTERVAL`]).
    fn load(&mut self, devices: &[(Option<String>, String)], cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let force_local = self
            .last_forced
            .is_none_or(|at| at.elapsed() >= FORCE_MIN_INTERVAL);
        for (device, _) in devices {
            let force = device.is_none() && force_local;
            if !force && !self.requested.insert(device.clone()) {
                continue;
            }
            self.requested.insert(device.clone());
            if force {
                self.last_forced = Some(Instant::now());
                self.loading = true;
            }
            let mut params = serde_json::json!({ "forceUsage": force });
            if let Some(device) = device {
                params["targetDeviceId"] = serde_json::json!(device);
            }
            let engine = engine.clone();
            let key = device.clone();
            self.tasks.push(cx.spawn(async move |this, cx| {
                let reply = engine
                    .client()
                    .call(methods::LIST_AGENT_ACCOUNTS, params)
                    .await
                    .ok()
                    .and_then(|v| serde_json::from_value::<AgentAccountsSnapshot>(v).ok());
                this.update(cx, |page, cx| {
                    if let Some(snapshot) = reply {
                        cx.default_global::<AccountsSnapshotCache>()
                            .0
                            .insert(key.clone(), snapshot);
                    }
                    if key.is_none() && force {
                        page.loading = false;
                    }
                    cx.notify();
                })
                .ok();
            }));
        }
    }

    /// Fixtures: the cache is seeded and there is no engine to ask.
    pub fn fixture_loaded(&mut self) {
        self.last_forced = Some(Instant::now());
        self.requested.insert(None);
    }

    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
    }

    fn render_window(
        &self,
        window: &AgentUsageWindow,
        now: DateTime<Utc>,
        theme: &Theme,
    ) -> AnyElement {
        let reset = format_reset(window.resets_at, now);
        let pace = pace(window, now);
        let pace_tint = match pace {
            Some(Pace::Out { .. }) => usage_color(UsageLevel::Critical, theme),
            Some(Pace::RunsOut { .. }) => match usage_level(window.used_fraction) {
                UsageLevel::Critical => usage_color(UsageLevel::Critical, theme),
                _ => usage_color(UsageLevel::Warn, theme),
            },
            _ => theme.text_muted,
        };
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_x(px(12.0))
            .child(render_usage_meter(window, theme))
            .children(reset.map(|reset| {
                div()
                    .text_size(crate::typography::ui_rems(11.5))
                    .text_color(theme.text_muted)
                    .child(SharedString::from(reset))
            }))
            .children(pace.map(|pace| {
                div()
                    .text_size(crate::typography::ui_rems(11.5))
                    .text_color(pace_tint)
                    .child(SharedString::from(pace_text(pace, now)))
            }))
            .into_any_element()
    }

    fn render_account(
        &self,
        account: &AgentAccount,
        first: bool,
        now: DateTime<Utc>,
        theme: &Theme,
    ) -> AnyElement {
        let (glyph, tint) = crate::pickers::harness_brand_icon(account.harness);
        let identity = account
            .email
            .clone()
            .or_else(|| account.display_name.clone())
            .unwrap_or_else(|| "Signed in".into());
        let mut meta: Vec<AnyElement> = Vec::new();
        if let Some(plan) = &account.plan_label {
            meta.push(
                div()
                    .child(SharedString::from(plan.clone()))
                    .into_any_element(),
            );
        }
        if account.active {
            meta.push(
                div()
                    .text_color(theme.accent)
                    .child("In use")
                    .into_any_element(),
            );
        }
        if account.sign_in_needed {
            meta.push(
                div()
                    .text_color(usage_color(UsageLevel::Warn, theme))
                    .child("Sign in again")
                    .into_any_element(),
            );
        } else if let Some(fetched) = account.usage_fetched_at {
            meta.push(
                div()
                    .child(SharedString::from(format!(
                        "Updated {}",
                        crate::cloud::ago(fetched, now)
                    )))
                    .into_any_element(),
            );
        }
        let body: AnyElement = if account.usage_windows.is_empty() {
            div()
                .text_size(crate::typography::ui_rems(11.5))
                .text_color(theme.text_muted)
                .child(SharedString::from(
                    account
                        .usage_error
                        .clone()
                        .unwrap_or_else(|| "No usage reported yet".into()),
                ))
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .children(
                    account
                        .usage_windows
                        .iter()
                        .map(|window| self.render_window(window, now, theme)),
                )
                .children(account.usage_error.clone().map(|error| {
                    div()
                        .text_size(crate::typography::ui_rems(11.5))
                        .text_color(theme.text_muted)
                        .child(SharedString::from(error))
                }))
                .into_any_element()
        };
        widgets::card_row(theme, first)
            .items_start()
            .child(
                div().pt(px(2.0)).child(
                    icon(glyph)
                        .size(px(16.0))
                        .flex_none()
                        .text_color(tint.unwrap_or(theme.text)),
                ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .child(widgets::row_title(
                                theme,
                                format!("{} · {identity}", provider_name(account.harness)),
                            ))
                            .when(!meta.is_empty(), |el| {
                                el.child(widgets::meta_line(theme, meta))
                            }),
                    )
                    .child(body),
            )
            .into_any_element()
    }
}

impl popover::ScrollRailHost for UsagePage {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.scroll.rail_scroll()
    }
}

impl Render for UsagePage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let devices = self.devices(cx);
        self.load(&devices, cx);
        let theme = Theme::of(cx).for_settings_surface();
        let now = Utc::now();
        let cache = cx
            .try_global::<AccountsSnapshotCache>()
            .map(|cache| cache.0.clone())
            .unwrap_or_default();
        let mut column = widgets::page_column()
            .child(widgets::page_header(&theme, "Usage", None))
            .child(widgets::page_subtitle(
                &theme,
                "Plan usage of every agent account, in use or not, with when each limit resets \
                 and where it’s heading at the current rate.",
            ));
        let several = devices.len() > 1;
        let mut shown = 0;
        for (device, name) in &devices {
            let Some(snapshot) = cache.get(device) else {
                if device.is_none() {
                    column = column.child(
                        widgets::section_card(&theme).child(
                            widgets::card_row(&theme, true)
                                .child(div().text_color(theme.text_muted).child("Loading usage…")),
                        ),
                    );
                }
                continue;
            };
            let accounts = page_accounts(snapshot);
            if accounts.is_empty() && device.is_some() {
                continue;
            }
            let mut card = widgets::section_card(&theme);
            if accounts.is_empty() {
                card = card.child(
                    widgets::card_row(&theme, true).child(
                        div()
                            .text_color(theme.text_muted)
                            .child("No signed-in agent reports usage. Sign in under Providers."),
                    ),
                );
            }
            for (ix, account) in accounts.iter().enumerate() {
                card = card.child(self.render_account(account, ix == 0, now, &theme));
            }
            shown += accounts.len();
            column = if several {
                column.child(widgets::section(&theme, name.clone(), card.mt_0()))
            } else {
                column.child(card)
            };
        }
        if self.loading && shown > 0 {
            column = column.child(
                div()
                    .mt(px(8.0))
                    .px(px(8.0))
                    .text_size(crate::typography::ui_rems(11.5))
                    .text_color(theme.text_muted)
                    .child("Updating…"),
            );
        }
        let scrollbar = popover::rail(self, "usage-page-scrollbar", &theme, cx);
        div()
            .id("usage-page-host")
            .relative()
            .size_full()
            .on_hover(cx.listener(Self::on_scroll_hovered))
            .child(
                crate::edge_fade::edge_faded(
                    16.0,
                    true,
                    true,
                    div()
                        .id("usage-page")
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

#[cfg(test)]
mod tests {
    use super::*;

    fn window(
        label: &str,
        used: f32,
        resets_in_hours: i64,
        now: DateTime<Utc>,
    ) -> AgentUsageWindow {
        AgentUsageWindow {
            label: label.into(),
            used_fraction: used,
            resets_at: Some(now + chrono::Duration::hours(resets_in_hours)),
        }
    }

    #[test]
    fn pace_carries_the_rate_so_far_forward() {
        let now = Utc::now();
        // A week window 3.5 days in (resets in 84h), 70% used: 0.2/day,
        // so the last 30% lasts 1.5 days, before the reset.
        let fast = window("Week", 0.7, 84, now);
        match pace(&fast, now) {
            Some(Pace::RunsOut { at }) => {
                let hours = (at - now).num_hours();
                assert!((35..=37).contains(&hours), "{hours}");
            }
            other => panic!("{other:?}"),
        }
        // 30% used halfway: lasts.
        assert_eq!(pace(&window("Week", 0.3, 84, now), now), Some(Pace::Lasts));
        // Used up: out until the reset.
        let out = window("Session", 1.0, 2, now);
        assert_eq!(
            pace(&out, now),
            Some(Pace::Out {
                until: out.resets_at.unwrap()
            })
        );
        // Too early to tell (a week window an hour in), an unknown span, or
        // no reset time.
        assert_eq!(pace(&window("Week", 0.1, 167, now), now), None);
        assert_eq!(pace(&window("Credits", 0.5, 10, now), now), None);
        assert_eq!(
            pace(
                &AgentUsageWindow {
                    label: "Week".into(),
                    used_fraction: 0.5,
                    resets_at: None
                },
                now
            ),
            None
        );
        assert_eq!(
            pace(&window("Session", 0.0, 2, now), now),
            Some(Pace::Lasts)
        );
    }

    #[test]
    fn pace_reads_as_a_moment() {
        let now = Utc::now();
        assert!(
            pace_text(
                Pace::RunsOut {
                    at: now + chrono::Duration::days(3)
                },
                now
            )
            .starts_with("At this rate, out by ")
        );
        assert_eq!(
            pace_text(Pace::Lasts, now),
            "On pace to last until it resets"
        );
        let weekday = format_moment(now + chrono::Duration::days(3), now);
        assert!(
            [
                "Monday",
                "Tuesday",
                "Wednesday",
                "Thursday",
                "Friday",
                "Saturday",
                "Sunday"
            ]
            .contains(&weekday.as_str()),
            "{weekday}"
        );
    }

    #[test]
    fn the_page_lists_every_account_in_use_or_not() {
        let snapshot: AgentAccountsSnapshot = serde_json::from_value(serde_json::json!({
            "accounts": [
                { "id": "a", "harness": "claude-code", "email": "a@x", "planLabel": null, "active": true },
                { "id": "b", "harness": "claude-code", "email": "b@x", "planLabel": null, "active": false },
                { "id": "c", "harness": "codex", "email": "c@x", "planLabel": null, "active": false },
            ],
            "warnings": [],
        }))
        .unwrap();
        let ids: Vec<_> = page_accounts(&snapshot)
            .iter()
            .map(|a| a.id.as_str())
            .collect();
        assert_eq!(ids, ["a", "b", "c"]);
    }
}
