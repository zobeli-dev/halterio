//! "Schedule" in a bug's Overview (H8, docs/design/hive.md §6): each
//! automation that messages the bug, in plain words, with its next run, its
//! last outcome and a switch. "Add…" opens the automation editor with the
//! bug chosen.
//!
//! A bug's timers live on the engine that holds its session (the one whose
//! agent's `create_automation` makes them). For a bug on this computer they
//! are the Automations page's own snapshot, already streamed. For a bug on
//! another computer they come over `ListAutomations` sent to it, every
//! 30 s while its Overview is shown and never waking a stopped Cloud
//! computer; this computer's own automations that message it are listed
//! too, saying where they run.

use super::*;
use halterio_proto::automations::{AutomationView, AutomationsSnapshot, PendingChange};
use halterio_proto::hive_schedule::{
    ASK_PREFILL, StateLine, ask_line, empty_line, proposed, runs_on, state_line, state_line_paused,
    timers,
    when_words,
};
use halterio_proto::HarnessId;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// How old a bug's timers on another computer may get while it is shown.
const TIMERS_FRESH_FOR: Duration = Duration::from_secs(30);

/// One bug's timers on another computer, as last read.
#[derive(Default)]
pub(super) struct BugTimers {
    pub(super) remote: Option<AutomationsSnapshot>,
    pub(super) read_at: Option<Instant>,
    loading: bool,
    pub(super) error: Option<SharedString>,
    /// Its host's Halterio can't list automations: no use asking again.
    pub(super) outdated: bool,
    /// The snapshot was handed in (fixtures, tests): it stands for the
    /// bug's host, whichever that is, and nothing is read.
    pinned: bool,
    /// Switches flipped here, by (engine, automation id), until the
    /// engine's list agrees or the call fails.
    flipped: HashMap<(Option<String>, String), bool>,
}

#[cfg(test)]
impl BugTimers {
    /// Timer `id`'s switch as drawn: a flip waiting for the engine, else
    /// the listed state.
    pub(super) fn switch(&self, id: &str) -> Option<bool> {
        self.flipped
            .iter()
            .find(|((_, flipped), _)| flipped == id)
            .map(|(_, on)| *on)
            .or_else(|| self.remote.as_ref()?.automation(id).map(engine_on))
    }
}

/// Where a bug lives, as far as its timers go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Host {
    /// This computer: the page's own snapshot.
    Here,
    /// A Cloud computer the Automations page can show.
    Cloud(String),
    /// Another computer (an account computer, a Direct Link host).
    Other(String),
}

impl Host {
    pub(super) fn of(state: &AppState, chat: &halterio_proto::Chat) -> Self {
        let id = chat.device_id.as_str();
        if id.is_empty() || Some(id) == state.local_device_id.as_deref() {
            Host::Here
        } else if state.is_cloud_computer(id) {
            Host::Cloud(id.to_owned())
        } else {
            Host::Other(id.to_owned())
        }
    }

    /// Its engine for a call: `None` is this computer's.
    pub(super) fn engine(&self) -> Option<String> {
        match self {
            Host::Here => None,
            Host::Cloud(id) | Host::Other(id) => Some(id.clone()),
        }
    }

    /// The Automations page can show its automations and make one there.
    pub(super) fn page_can_show(&self) -> bool {
        !matches!(self, Host::Other(_))
    }
}

/// One timer as the block draws it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct TimerRow {
    /// The engine it runs on: `None` is this computer's.
    pub engine: Option<String>,
    pub id: String,
    pub name: SharedString,
    pub when: String,
    pub line: StateLine,
    /// The switch as drawn (a flip waiting for the engine shows at once).
    pub on: bool,
    /// The switch as the engine has it.
    pub engine_on: bool,
    /// A click opens it in the Automations page.
    pub opens: bool,
}

/// A change an agent proposed for the bug, waiting for approval.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct PendingRow {
    pub engine: Option<String>,
    pub id: String,
    pub name: SharedString,
}

/// Whether the switch is on: on, and not paused or stopped.
fn engine_on(view: &AutomationView) -> bool {
    view.automation.enabled && view.error.is_none() && view.stopped.is_none()
}

/// The rows for `bug` from its host's snapshot and, for a bug elsewhere,
/// this computer's; `place` names a computer ("this computer", "Studio")
/// and `next` says when a run is. A `paused` bug's own computer skips its
/// timers (H11), and their rows say so. Pure.
pub(super) fn timer_rows(
    bug: &str,
    paused: bool,
    host: &Host,
    host_snapshot: Option<&AutomationsSnapshot>,
    here_snapshot: Option<&AutomationsSnapshot>,
    flipped: &HashMap<(Option<String>, String), bool>,
    place: &dyn Fn(&str) -> String,
    next: &dyn Fn(DateTime<Utc>) -> String,
) -> (Vec<TimerRow>, Vec<PendingRow>) {
    let mut sources: Vec<(Option<String>, &AutomationsSnapshot)> = Vec::new();
    if let Some(snapshot) = host_snapshot {
        sources.push((host.engine(), snapshot));
    }
    if *host != Host::Here
        && let Some(snapshot) = here_snapshot
    {
        sources.push((None, snapshot));
    }
    let mut rows = Vec::new();
    let mut pending = Vec::new();
    for (engine, snapshot) in sources {
        let theirs = engine == host.engine();
        let name_of = |id: &str| snapshot.automation(id).map(|v| v.automation.name.clone());
        let opens = engine.is_none() || matches!(host, Host::Cloud(_)) && theirs;
        for view in timers(snapshot, bug) {
            let next = view.next_run_at.map(next);
            let mut line = if paused && theirs {
                state_line_paused(view, next.as_deref())
            } else {
                state_line(view, next.as_deref())
            };
            if !theirs {
                line.text.push_str(&runs_on(&place(engine.as_deref().unwrap_or(""))));
            }
            let id = view.automation.id.clone();
            let on = engine_on(view);
            rows.push(TimerRow {
                on: flipped
                    .get(&(engine.clone(), id.clone()))
                    .copied()
                    .unwrap_or(on),
                engine_on: on,
                engine: engine.clone(),
                name: view.automation.name.clone().into(),
                when: when_words(view, &name_of),
                line,
                id,
                opens,
            });
        }
        // The page reviews changes on this computer and a Cloud computer.
        if opens {
            pending.extend(proposed(snapshot, bug).into_iter().map(|change: &PendingChange| {
                PendingRow {
                    engine: engine.clone(),
                    id: change.id.clone(),
                    name: if change.proposed.name.trim().is_empty() {
                        "A new timer".into()
                    } else {
                        change.proposed.name.clone().into()
                    },
                }
            }));
        }
    }
    (rows, pending)
}

/// The first letter up: "the Cloud computer" starts a sentence.
fn sentence_case(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

impl Shell {
    /// Read a bug's timers from its computer again when the last read is
    /// stale. A bug on this computer has them in the page's snapshot; a
    /// Cloud computer that is asleep isn't asked (looking never wakes it).
    fn refresh_bug_timers(&mut self, chat_id: &str, host: &Host, cx: &mut Context<Self>) {
        let Some(target) = host.engine() else {
            return;
        };
        let asleep = matches!(host, Host::Cloud(id) if !self.state.read(cx).cloud_computer_awake(id));
        let timers = self
            .hive
            .overview
            .timers
            .entry(chat_id.to_owned())
            .or_default();
        let fresh = timers
            .read_at
            .is_some_and(|at| at.elapsed() < TIMERS_FRESH_FOR);
        if timers.pinned || timers.loading || fresh || timers.outdated || asleep {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        timers.loading = true;
        timers.read_at = Some(Instant::now());
        let computer = super::host_line::place(self.state.read(cx), &target);
        let params = serde_json::json!({ "targetDeviceId": target });
        let chat_id = chat_id.to_owned();
        cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call_as::<AutomationsSnapshot>(methods::LIST_AUTOMATIONS, params)
                .await;
            this.update(cx, |shell, cx| {
                let timers = shell.hive.overview.timers.entry(chat_id).or_default();
                timers.loading = false;
                match result {
                    Ok(snapshot) => {
                        // What the engine says now replaces what was flipped.
                        let engine = Some(target.clone());
                        timers.flipped.retain(|(at, _), _| *at != engine);
                        timers.remote = Some(snapshot);
                        timers.error = None;
                        timers.outdated = false;
                    }
                    // A failed read keeps what was known.
                    Err(error) => {
                        timers.outdated = crate::user_error::classify_rpc(&error)
                            == crate::user_error::Cause::Outdated;
                        timers.error = Some(if timers.outdated {
                            format!("Update {computer} to see its timers here").into()
                        } else {
                            crate::user_error::rpc(
                                &format!("read the timers on {computer}"),
                                &error,
                            )
                            .into()
                        });
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Turn a timer on or off on its engine. The switch flips at once and
    /// goes back, with a toast, when the engine says no.
    fn flip_bug_timer(
        &mut self,
        chat_id: String,
        engine_id: Option<String>,
        id: String,
        on: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            let message = crate::user_error::engine_unavailable(self.state.read(cx));
            crate::toast::error(cx, message);
            return;
        };
        let mut params = serde_json::json!({ "id": id, "enabled": on });
        if let Some(target) = &engine_id {
            params["targetDeviceId"] = target.clone().into();
            // The switch does something: a stopped Cloud computer starts.
            if self.state.read(cx).is_cloud_computer(target) {
                params[halterio_proto::cloud_chats::WAKE_CLOUD_COMPUTER_PARAM] = true.into();
            }
        }
        let key = (engine_id.clone(), id);
        self.hive
            .overview
            .timers
            .entry(chat_id.clone())
            .or_default()
            .flipped
            .insert(key.clone(), on);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::SET_AUTOMATION_ENABLED, params)
                .await;
            this.update(cx, |shell, cx| {
                let timers = shell.hive.overview.timers.entry(chat_id).or_default();
                match result {
                    Ok(_) => {
                        // Read the other computer again for its new state.
                        if engine_id.is_some() && !timers.pinned {
                            timers.read_at = None;
                        }
                    }
                    Err(error) => {
                        timers.flipped.remove(&key);
                        let action = if on {
                            "turn the timer on"
                        } else {
                            "turn the timer off"
                        };
                        crate::toast::error(cx, crate::user_error::rpc(action, &error));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The Automations page, with `then` done to it once it is shown.
    fn open_automations_with(
        &mut self,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut crate::automations::AutomationsPage, &mut Context<crate::automations::AutomationsPage>),
    ) {
        // Through the history, so Back returns to the bug.
        self.open_nav_page(Route::Automations, NavEntry::Automations, cx);
        let page = self.automations_page(cx);
        page.update(cx, then);
    }

    /// The Schedule block, between Done and Hive’s mind.
    pub(super) fn render_overview_schedule(
        &mut self,
        chat_id: &str,
        name: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let chat = self
            .state
            .read(cx)
            .chats
            .iter()
            .find(|chat| chat.id == chat_id)
            .cloned()?;
        let host = Host::of(self.state.read(cx), &chat);
        self.refresh_bug_timers(chat_id, &host, cx);
        // This computer's snapshot: the page streams it (made here when the
        // sidebar hasn't made it yet).
        let here = if self.state.read(cx).engine().is_some() {
            self.automations_page(cx)
                .read(cx)
                .local_snapshot()
                .cloned()
        } else {
            None
        };
        let state = self.state.read(cx);
        let timers = self.hive.overview.timers.get(chat_id);
        let pinned = timers.is_some_and(|t| t.pinned);
        let host_snapshot = match (&host, pinned) {
            (_, true) => timers.and_then(|t| t.remote.as_ref()),
            (Host::Here, false) => here.as_ref(),
            (_, false) => timers.and_then(|t| t.remote.as_ref()),
        };
        let here_snapshot = if pinned && host == Host::Here {
            None
        } else {
            here.as_ref()
        };
        let empty = HashMap::new();
        let flipped = timers.map_or(&empty, |t| &t.flipped);
        let place = |id: &str| super::host_line::place(state, id);
        let (rows, pending) = timer_rows(
            chat_id,
            super::paused::bug_paused(state, chat_id),
            &host,
            host_snapshot,
            here_snapshot,
            flipped,
            &place,
            &crate::automations::when,
        );
        let computer = host
            .engine()
            .map(|id| super::host_line::place(state, &id))
            .unwrap_or_else(|| "this computer".into());
        let read = host_snapshot.is_some();
        let takes_webhooks = host_snapshot.is_some_and(|s| s.webhooks);
        let asleep = matches!(&host, Host::Cloud(id) if !state.cloud_computer_awake(id));
        let error = timers.and_then(|t| t.error.clone());
        let outdated = timers.is_some_and(|t| t.outdated);
        // "Add…" where the page can make one: the bug's computer is this one
        // or a Cloud computer, and its session has a project there.
        let add = (host.page_can_show() && chat.space_id.is_some()).then(|| {
            (
                host.engine(),
                chat.space_id.clone().unwrap_or_default(),
                chat.config
                    .as_ref()
                    .map_or(HarnessId::ClaudeCode, |config| config.harness),
            )
        });
        // A flip the engine now agrees with is done.
        let settled: Vec<(Option<String>, String)> = rows
            .iter()
            .filter(|row| flipped.get(&(row.engine.clone(), row.id.clone())) == Some(&row.engine_on))
            .map(|row| (row.engine.clone(), row.id.clone()))
            .collect();
        if let Some(timers) = self.hive.overview.timers.get_mut(chat_id) {
            for key in settled {
                timers.flipped.remove(&key);
            }
        }

        let mut heading = div()
            .mt(px(20.0))
            .mb(px(6.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .text_size(crate::typography::ui_rems(12.0))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.text_muted)
            .child("Schedule")
            .when(!rows.is_empty(), |el| {
                el.child(
                    div()
                        .text_color(theme.text_faint)
                        .child(SharedString::from(rows.len().to_string())),
                )
            });
        if let Some((target, project, harness)) = add.clone() {
            let bug = chat_id.to_owned();
            heading = heading.child(
                div()
                    .id("hive-schedule-add")
                    .debug_selector(|| "hive-schedule-add".into())
                    .ml_auto()
                    .px(px(6.0))
                    .py(px(2.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(crate::theme::ink(0.08)))
                    .font_weight(gpui::FontWeight::NORMAL)
                    .tooltip(crate::settings::widgets::text_tooltip(format!(
                        "Add a timer that messages {name}"
                    )))
                    .child(icon(icons::PLUS).size(px(12.0)).text_color(theme.text_muted))
                    .child("Add…")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let (target, bug, project) = (target.clone(), bug.clone(), project.clone());
                        this.open_automations_with(cx, move |page, cx| {
                            page.open_new_message(target, bug, project, harness, cx)
                        });
                    })),
            );
        }
        // H15: a message from outside, beside "Add…" (`outside`), only where
        // the bug's computer takes webhooks (an older one would save a Run now).
        let outside = add.clone().filter(|_| takes_webhooks);
        heading = heading.children(self.render_outside_add(outside, chat_id, name, theme, cx));
        let mut block = div().flex().flex_col().child(heading);
        let quiet = |text: SharedString| {
            div()
                .py(px(6.0))
                .text_size(crate::typography::ui_rems(13.0))
                .text_color(theme.text_faint)
                .child(text)
        };

        for row in &rows {
            block = block.child(self.render_timer_row(chat_id, row, theme, cx));
        }
        for change in &pending {
            block = block.child(self.render_pending_timer(change, theme, cx));
        }
        // The bug's own computer couldn't be read: said whatever else is
        // listed, so a timer from this computer doesn't hide it.
        if !read {
            let status = if host != Host::Here && asleep {
                quiet(
                    format!(
                        "{} is asleep: its timers show when it’s back",
                        sentence_case(&computer)
                    )
                    .into(),
                )
            } else if let Some(error) = error.clone() {
                if outdated {
                    quiet(error)
                } else {
                    div()
                        .py(px(6.0))
                        .text_size(crate::typography::ui_rems(13.0))
                        .text_color(theme.danger)
                        .child(error)
                }
            } else {
                quiet("Reading the timers…".into())
            };
            block = block.child(
                div()
                    .debug_selector(|| "hive-schedule-host-status".into())
                    .child(status),
            );
        } else if rows.is_empty() && pending.is_empty() {
            if add.is_some() {
                block = block.child(quiet(empty_line(name).into()));
            } else {
                block = block.child(quiet("No timers".into()));
            }
        }
        // Elsewhere, the bug makes its own: the page can't reach its computer.
        if add.is_none() {
            block = block.child(
                div()
                    .id("hive-schedule-ask")
                    .debug_selector(|| "hive-schedule-ask".into())
                    .py(px(4.0))
                    .px(px(8.0))
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .hover(|el| el.bg(crate::theme::ink(0.06)))
                    .text_size(crate::typography::ui_rems(12.0))
                    .text_color(theme.text_muted)
                    .child(SharedString::from(ask_line(name, &computer)))
                    .on_click(cx.listener(|this, _, window, cx| {
                        // What the person has typed stays: the example
                        // only fills an empty field.
                        if !this.composer.read(cx).has_draft(cx) {
                            this.composer.update(cx, |composer, cx| {
                                composer.prefill(ASK_PREFILL.to_owned(), cx)
                            });
                        }
                        let handle = this.composer.focus_handle(cx);
                        window.focus(&handle, cx);
                    })),
            );
        }
        Some(block.into_any_element())
    }

    /// One timer: its name over when it runs and what it does next, and
    /// its switch.
    fn render_timer_row(
        &self,
        bug: &str,
        row: &TimerRow,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover = theme.glass_hover();
        let selector = row.id.clone();
        let line_color = if row.line.danger {
            theme.danger
        } else {
            theme.text_muted
        };
        let switch = {
            let (bug, engine, id, on) = (bug.to_owned(), row.engine.clone(), row.id.clone(), row.on);
            let selector = row.id.clone();
            div()
                .id(SharedString::from(format!("hive-schedule-switch-{}", row.id)))
                .debug_selector(move || format!("hive-schedule-switch-{selector}"))
                .flex_none()
                .h(px(18.0))
                .flex()
                .items_center()
                .cursor_pointer()
                .aria_label(SharedString::from(if on {
                    format!("Turn off {}", row.name)
                } else {
                    format!("Turn on {}", row.name)
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.flip_bug_timer(bug.clone(), engine.clone(), id.clone(), !on, cx);
                }))
                .child(crate::settings::widgets::toggle_switch(
                    theme,
                    on,
                    SharedString::from(format!("hive-schedule-toggle-{}", row.id)),
                ))
        };
        let mut el = div()
            .id(SharedString::from(format!("hive-schedule-{}", row.id)))
            .debug_selector(move || format!("hive-schedule-{selector}"))
            .py(px(6.0))
            .px(px(8.0))
            .gap(px(10.0))
            .flex()
            .flex_row()
            .items_start()
            .rounded(px(8.0))
            .child(
                div().flex_none().h(px(18.0)).flex().items_center().child(
                    icon(icons::CLOCK_CIRCLE)
                        .size(px(12.0))
                        .text_color(theme.text_faint),
                ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .child(
                        div()
                            .truncate()
                            .text_size(crate::typography::ui_rems(13.0))
                            .line_height(px(18.0))
                            .text_color(theme.text.opacity(0.9))
                            .child(row.name.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(crate::typography::ui_rems(12.0))
                            .line_height(px(16.0))
                            .text_color(theme.text_muted)
                            .child(SharedString::from(row.when.clone())),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(crate::typography::ui_rems(12.0))
                            .line_height(px(16.0))
                            .text_color(line_color)
                            .child(SharedString::from(row.line.text.clone())),
                    ),
            )
            .child(switch);
        if row.opens {
            let (engine, id) = (row.engine.clone(), row.id.clone());
            el = el
                .cursor_pointer()
                .hover(move |el| el.bg(hover))
                .aria_label(SharedString::from(format!("Open {}", row.name)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let (engine, id) = (engine.clone(), id.clone());
                    this.open_automations_with(cx, move |page, cx| {
                        page.open_automation_on(engine, &id, cx)
                    });
                }));
        }
        el.into_any_element()
    }

    /// A timer an agent proposed for the bug: "Review…" opens the changes
    /// waiting in the Automations page.
    fn render_pending_timer(
        &self,
        change: &PendingRow,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selector = change.id.clone();
        let engine = change.engine.clone();
        div()
            .id(SharedString::from(format!("hive-schedule-pending-{}", change.id)))
            .debug_selector(move || format!("hive-schedule-pending-{selector}"))
            .py(px(6.0))
            .px(px(8.0))
            .gap(px(10.0))
            .flex()
            .flex_row()
            .items_start()
            .child(
                div().flex_none().h(px(18.0)).flex().items_center().child(
                    icon(icons::CLOCK_CIRCLE)
                        .size(px(12.0))
                        .text_color(theme.text_faint),
                ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .child(
                        div()
                            .truncate()
                            .text_size(crate::typography::ui_rems(13.0))
                            .line_height(px(18.0))
                            .text_color(theme.text.opacity(0.9))
                            .child(change.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(crate::typography::ui_rems(12.0))
                            .line_height(px(16.0))
                            .text_color(theme.text_muted)
                            .child("Waiting for your approval"),
                    ),
            )
            .child(
                div()
                    .id(SharedString::from(format!(
                        "hive-schedule-review-{}",
                        change.id
                    )))
                    .debug_selector({
                        let id = change.id.clone();
                        move || format!("hive-schedule-review-{id}")
                    })
                    .flex_none()
                    .px(px(6.0))
                    .py(px(1.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(crate::theme::ink(0.08)))
                    .text_size(crate::typography::ui_rems(12.0))
                    .text_color(theme.text_muted)
                    .child("Review…")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let engine = engine.clone();
                        this.open_automations_with(cx, move |page, cx| {
                            page.open_overview_on(engine, cx)
                        });
                    })),
            )
            .into_any_element()
    }

    /// Fixture and test hook: `snapshot` stands for the bug's computer's
    /// automations, and nothing is read.
    pub fn fixture_hive_timers(
        &mut self,
        chat_id: String,
        snapshot: AutomationsSnapshot,
        cx: &mut Context<Self>,
    ) {
        let timers = self.hive.overview.timers.entry(chat_id).or_default();
        timers.remote = Some(snapshot);
        timers.pinned = true;
        timers.read_at = Some(Instant::now() + Duration::from_secs(3600));
        cx.notify();
    }
}
