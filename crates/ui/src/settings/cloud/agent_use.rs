//! Settings → Cloud → How agents use Cloud (docs/design/cloud-providers.md
//! §5): as many machines as agents need or the person's own maximum, when to
//! warn, and when idle machines stop. The edge keeps it, one per person and
//! organization, so a change here holds in every app; an edge from before it
//! has no such section. Only a click or a typed number saves anything.

use std::collections::BTreeMap;

use gpui::{
    AnyElement, Context, Entity, Focusable, SharedString, Subscription, Task, div, prelude::*, px,
};
use halterio_proto::{CloudProviders, CloudUse, CloudUseField, PROVIDER_SIGN_INS};
use halterio_rpc::methods;

use super::CloudPage;
use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::popover;
use crate::settings::widgets;
use crate::theme::Theme;

/// What "At most" starts at when it is picked first.
const FIRST_MAXIMUM: u32 = 4;

/// Few enough that "Never" is in view when the menu opens.
const IDLE_CHOICES: &[u32] = &[5, 15, 30, 60, 120, 240, 1440];
const WARN_CHOICES: &[u32] = &[2, 3, 5, 8, 12, 16, 50];
const DELETE_CHOICES: &[u32] = &[1, 3, 7, 14, 30, 90, 365];

/// The section's selects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pick {
    Most,
    Warn,
    ComputerIdle,
    SandboxIdle,
    Delete,
}

/// One thing changed here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    Number(CloudUseField, Option<u32>),
    SignIns(bool),
}

impl Change {
    /// Its name in `SetCloudUse`.
    fn key(self) -> &'static str {
        match self {
            Self::Number(field, _) => field.as_str(),
            Self::SignIns(_) => PROVIDER_SIGN_INS,
        }
    }

    fn value(self) -> serde_json::Value {
        match self {
            Self::Number(_, value) => serde_json::json!(value),
            Self::SignIns(on) => on.into(),
        }
    }

    fn apply(self, set: &mut CloudUse) {
        match self {
            Self::Number(field, value) => set.set(field, value),
            Self::SignIns(on) => set.provider_sign_ins = Some(on),
        }
    }
}

pub(super) struct AgentUse {
    selects: [widgets::SelectState; 5],
    /// The maximum, typed.
    most: Entity<ComposerInput>,
    /// What [`Self::most`] was last set to from the setting.
    most_shown: Option<u32>,
    /// Changed here and not answered yet: shown at once, put back when the
    /// edge says no.
    unsaved: BTreeMap<&'static str, Change>,
    /// Of those, the ones not sent yet: one call at a time, so the last
    /// change made is the one kept.
    queued: BTreeMap<&'static str, serde_json::Value>,
    task: Option<Task<()>>,
}

impl AgentUse {
    pub(super) fn new(cx: &mut Context<CloudPage>) -> (Self, Subscription) {
        let most = cx.new(|cx| ComposerInput::new("4", cx).with_single_line());
        let subscription = cx.subscribe(&most, |page: &mut CloudPage, _, event, cx| match event {
            ComposerInputEvent::Submitted => page.apply_maximum(cx),
            ComposerInputEvent::Edited => cx.notify(),
            _ => {}
        });
        (
            Self {
                selects: Default::default(),
                most,
                most_shown: None,
                unsaved: BTreeMap::new(),
                queued: BTreeMap::new(),
                task: None,
            },
            subscription,
        )
    }

    fn select(&mut self, pick: Pick) -> &mut widgets::SelectState {
        &mut self.selects[pick as usize]
    }
}

fn plural(n: u32, one: &str) -> String {
    match n {
        1 => format!("1 {one}"),
        n => format!("{n} {one}s"),
    }
}

/// "45 minutes", "2 hours", "1 hour 30 minutes".
fn minutes_text(minutes: u32) -> String {
    match (minutes / 60, minutes % 60) {
        (0, rest) => plural(rest, "minute"),
        (hours, 0) => plural(hours, "hour"),
        (hours, rest) => format!("{} {}", plural(hours, "hour"), plural(rest, "minute")),
    }
}

/// A choice as its select shows it.
fn choice_text(field: CloudUseField, value: Option<u32>) -> String {
    match (value, field) {
        (None, _) => "Never".into(),
        (Some(n), CloudUseField::WarnAt | CloudUseField::MaxRunning) => {
            format!("From {}", plural(n, "machine"))
        }
        (Some(n), CloudUseField::DeleteStoppedDays) => format!("After {}", plural(n, "day")),
        (Some(n), CloudUseField::ComputerIdleMinutes | CloudUseField::SandboxIdleMinutes) => {
            format!("After {}", minutes_text(n))
        }
    }
}

/// What can be picked, "Never" last. A number set in another app is among
/// them.
fn choices(field: CloudUseField, current: Option<u32>) -> Vec<Option<u32>> {
    let mut all = match field {
        CloudUseField::WarnAt | CloudUseField::MaxRunning => WARN_CHOICES,
        CloudUseField::DeleteStoppedDays => DELETE_CHOICES,
        CloudUseField::ComputerIdleMinutes | CloudUseField::SandboxIdleMinutes => IDLE_CHOICES,
    }
    .to_vec();
    if let Some(current) = current
        && !all.contains(&current)
    {
        all.push(current);
        all.sort_unstable();
    }
    all.into_iter().map(Some).chain([None]).collect()
}

/// The typed maximum; `None` for one the edge wouldn't take.
fn parse_maximum(typed: &str) -> Option<u32> {
    typed
        .trim()
        .parse()
        .ok()
        .filter(|most| CloudUseField::MaxRunning.allows(*most))
}

impl CloudPage {
    /// The setting as the page shows it: the edge's, with what was changed
    /// here and isn't answered yet.
    fn shown_use(&self, cx: &gpui::App) -> Option<CloudUse> {
        let mut set = self.state.read(cx).cloud_use.clone()?;
        for change in self.agent_use.unsaved.values() {
            change.apply(&mut set);
        }
        Some(set)
    }

    /// The typed maximum follows the setting where that changed (another
    /// app, or put back). Turned off, the number stays for next time.
    pub(super) fn sync_agent_use(&mut self, cx: &mut Context<Self>) {
        let Some(most) = self.shown_use(cx).and_then(|set| set.max_running) else {
            return;
        };
        if self.agent_use.most_shown == Some(most) {
            return;
        }
        self.agent_use.most_shown = Some(most);
        self.agent_use
            .most
            .update(cx, |input, cx| input.set_text(most.to_string(), cx));
    }

    fn save_use(&mut self, field: CloudUseField, value: Option<u32>, cx: &mut Context<Self>) {
        self.save_change(Change::Number(field, value), cx);
    }

    fn save_change(&mut self, change: Change, cx: &mut Context<Self>) {
        let Some(shown) = self.shown_use(cx) else {
            return;
        };
        let mut changed = shown.clone();
        change.apply(&mut changed);
        if changed == shown {
            return;
        }
        if self.state.read(cx).engine().is_none() {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        }
        self.agent_use.unsaved.insert(change.key(), change);
        self.agent_use.queued.insert(change.key(), change.value());
        self.error = None;
        self.sync_agent_use(cx);
        cx.notify();
        if self.agent_use.task.is_none() {
            self.send_use(cx);
        }
    }

    /// Send what is queued, then what was changed meanwhile.
    fn send_use(&mut self, cx: &mut Context<Self>) {
        let sent = std::mem::take(&mut self.agent_use.queued);
        let engine = self.state.read(cx).engine().cloned();
        let (Some(engine), false) = (engine, sent.is_empty()) else {
            self.agent_use.task = None;
            return;
        };
        self.agent_use.task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call_as::<CloudUse>(methods::SET_CLOUD_USE, serde_json::json!(sent))
                .await;
            this.update(cx, |page, cx| {
                // Changed again since: that one is still to be sent.
                let again = &page.agent_use.queued;
                let settled: Vec<_> = sent
                    .into_keys()
                    .filter(|key| !again.contains_key(key))
                    .collect();
                page.agent_use
                    .unsaved
                    .retain(|key, _| !settled.contains(key));
                match result {
                    Ok(set) => page.state.update(cx, |state, cx| {
                        state.cloud_use_changed(set, cx);
                        // What runs, and the warning, by the new number.
                        state.refresh_cloud_status(cx);
                    }),
                    Err(error) => {
                        page.error = Some(
                            crate::user_error::rpc("change how agents use Cloud", &error).into(),
                        )
                    }
                }
                page.sync_agent_use(cx);
                page.send_use(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    fn apply_maximum(&mut self, cx: &mut Context<Self>) {
        // One that can't be is said beside the field.
        if let Some(most) = parse_maximum(self.agent_use.most.read(cx).text()) {
            self.agent_use.most_shown = Some(most);
            self.save_use(CloudUseField::MaxRunning, Some(most), cx);
        }
        cx.notify();
    }

    /// Fixtures: when to stop idle sandboxes, being picked.
    pub fn fixture_open_use(&mut self, cx: &mut Context<Self>) {
        self.agent_use.select(Pick::SandboxIdle).open(1);
        cx.notify();
    }

    /// Fixtures: a maximum typed and not saved.
    pub fn fixture_type_maximum(&mut self, typed: &str, cx: &mut Context<Self>) {
        self.agent_use
            .most
            .update(cx, |input, cx| input.set_text(typed, cx));
        cx.notify();
    }

    /// "As many as they need", or "At most" with the number to type.
    fn maximum_control(
        &mut self,
        set: &CloudUse,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let typed = self.agent_use.most.read(cx).text().trim().to_string();
        let limited = set.max_running.is_some();
        let edited =
            limited && parse_maximum(&typed).is_some_and(|most| Some(most) != set.max_running);
        let select = widgets::select(
            "cloud-use-most",
            "Machines agents may run at once",
            theme,
            |page: &mut Self| page.agent_use.select(Pick::Most),
        )
        .options(
            ["As many as they need", "At most"].map(widgets::SelectOption::new),
            usize::from(limited),
        )
        .width(if limited { 100.0 } else { 188.0 })
        .menu_width(200.0)
        .on_select(|page, ix, window, cx| {
            if ix == 0 {
                return page.save_use(CloudUseField::MaxRunning, None, cx);
            }
            let most = parse_maximum(page.agent_use.most.read(cx).text()).unwrap_or(FIRST_MAXIMUM);
            page.save_use(CloudUseField::MaxRunning, Some(most), cx);
            let input = page.agent_use.most.clone();
            window.focus(&input.focus_handle(cx), cx);
            input.update(cx, |input, cx| input.select_all_text(cx));
        })
        .render(&self.agent_use.selects[Pick::Most as usize], cx);
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.0))
            .when(edited, |el| {
                el.child(
                    widgets::text_action(theme, widgets::ActionTone::Solid, "Save")
                        .id("cloud-use-most-save")
                        .debug_selector(|| "cloud-use-most-save".into())
                        .tab_index(0)
                        .role(gpui::Role::Button)
                        .focus_visible(|s| s.border_2().border_color(theme.accent))
                        .on_click(cx.listener(|page, _, _, cx| page.apply_maximum(cx))),
                )
            })
            .child(select)
            .when(limited, |el| {
                el.child(div().w(px(64.0)).child(popover::dialog_field(
                    self.agent_use.most.clone().into_any_element(),
                )))
                .child(
                    div()
                        .text_size(crate::typography::ui_rems(13.0))
                        .text_color(theme.text_muted)
                        .child("at once"),
                )
            })
            .into_any_element()
    }

    fn choice_control(
        &mut self,
        pick: Pick,
        field: CloudUseField,
        label: &'static str,
        value: Option<u32>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let offered = choices(field, value);
        let picked = offered
            .iter()
            .position(|choice| *choice == value)
            .unwrap_or(0);
        widgets::select(
            SharedString::from(format!("cloud-use-{}", field.as_str())),
            label,
            theme,
            move |page: &mut Self| page.agent_use.select(pick),
        )
        .options(
            offered
                .iter()
                .map(|choice| widgets::SelectOption::new(choice_text(field, *choice))),
            picked,
        )
        .width(188.0)
        .on_select(move |page, ix, _, cx| {
            if let Some(value) = offered.get(ix) {
                page.save_use(field, *value, cx);
            }
        })
        .render(&self.agent_use.selects[pick as usize], cx)
        .into_any_element()
    }

    /// Whether new Cloud computers start with the person's sign-ins at the
    /// provider. `None` where no provider of theirs has any to give.
    fn sign_ins_row(
        &self,
        set: &CloudUse,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let on = set.provider_sign_ins?;
        let words = SignInWords::of(self.state.read(cx).cloud_providers());
        let accent = theme.accent;
        let switch = widgets::toggle_switch(theme, on, "cloud-use-sign-ins")
            .id("cloud-use-sign-ins")
            .debug_selector(|| "cloud-use-sign-ins".into())
            .cursor_pointer()
            .tab_index(0)
            .role(gpui::Role::Switch)
            .aria_label(words.title.clone())
            .aria_toggled(if on {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .focus_visible(move |s| s.border_2().border_color(accent).opacity(1.0))
            .on_click(cx.listener(move |page, _, _, cx| {
                page.save_change(Change::SignIns(!on), cx)
            }))
            .into_any_element();
        let note = if on { words.on } else { words.off };
        Some(setting_row(
            theme,
            false,
            words.title,
            super::text(theme.text_muted, note),
            switch,
        ))
    }

    /// The section; `None` at an edge without the setting, or while there is
    /// no Cloud to use.
    pub(super) fn render_agent_use(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.computers.is_none() && self.sandboxes.list.is_none() {
            return None;
        }
        // Nothing connected and no machine left: nothing it would be about.
        let connected = self
            .state
            .read(cx)
            .cloud_providers()
            .is_none_or(|list| !list.connections.is_empty());
        if !connected
            && self
                .computers
                .as_ref()
                .is_none_or(|list| list.computers.is_empty())
        {
            return None;
        }
        let set = self.shown_use(cx)?;
        let typed = parse_maximum(self.agent_use.most.read(cx).text());
        let (tone, most) = match set.max_running {
            None => (
                theme.text_muted,
                "Agents start the sandboxes their work asks for. Your cloud provider bills you for each one.",
            ),
            Some(_) if typed.is_none() => (theme.warning_muted, "Choose a number from 1 to 1000."),
            Some(_) => (
                theme.text_muted,
                "Counts sandboxes and the machines of Cloud sessions, not the Cloud computers you add. At the maximum an idle one makes room. One at work is never stopped.",
            ),
        };
        let maximum = self.maximum_control(&set, theme, cx);
        let warn = self.choice_control(
            Pick::Warn,
            CloudUseField::WarnAt,
            "Warn me when many run",
            set.warn_at,
            theme,
            cx,
        );
        let computers = self.choice_control(
            Pick::ComputerIdle,
            CloudUseField::ComputerIdleMinutes,
            "Stop idle Cloud computers",
            set.computer_idle_minutes,
            theme,
            cx,
        );
        let sandboxes = self.choice_control(
            Pick::SandboxIdle,
            CloudUseField::SandboxIdleMinutes,
            "Stop idle sandboxes",
            set.sandbox_idle_minutes,
            theme,
            cx,
        );
        let delete = self.choice_control(
            Pick::Delete,
            CloudUseField::DeleteStoppedDays,
            "Delete stopped sandboxes",
            set.delete_stopped_days,
            theme,
            cx,
        );
        let note = |value: Option<u32>, some: &'static str, never: &'static str| {
            super::text(theme.text_muted, if value.is_some() { some } else { never })
        };
        let card = widgets::section_card(theme)
            .mt_0()
            .child(setting_row(
                theme,
                true,
                "Machines agents may run at once",
                super::text(tone, most),
                maximum,
            ))
            .child(setting_row(
                theme,
                false,
                "Warn me when many run",
                note(
                    set.warn_at,
                    "Counts every machine that runs in your cloud provider accounts. A warning stops nothing.",
                    "However many machines run, nothing says so.",
                ),
                warn,
            ))
            .child(setting_row(
                theme,
                false,
                "Stop idle Cloud computers",
                note(
                    set.computer_idle_minutes,
                    "One starts again when you need it.",
                    "They run, and your provider bills you, until you stop them.",
                ),
                computers,
            ))
            .child(setting_row(
                theme,
                false,
                "Stop idle sandboxes",
                note(
                    set.sandbox_idle_minutes,
                    "Also the machines of Cloud sessions. One starts again when an agent needs it.",
                    "They and the machines of Cloud sessions run, and your provider bills you, until you stop them.",
                ),
                sandboxes,
            ))
            .child(setting_row(
                theme,
                false,
                "Delete stopped sandboxes",
                note(
                    set.delete_stopped_days,
                    "Their build caches go with them. The sessions’ files aren’t affected.",
                    "Halterio keeps them until you or their session deletes them. Your provider may delete them sooner.",
                ),
                delete,
            ))
            .children(self.sign_ins_row(&set, theme, cx));
        Some(
            widgets::section(theme, "How agents use Cloud", card)
                // What "never" can't promise at a provider of theirs.
                .when_some(
                    set.note.filter(|note| !note.trim().is_empty()),
                    |el, note| el.child(super::note_line(theme, note)),
                )
                .into_any_element(),
        )
    }
}

/// What the sign-ins row says, by the providers connected that have some.
struct SignInWords {
    title: String,
    on: String,
    off: String,
}

impl SignInWords {
    fn of(list: Option<&CloudProviders>) -> Self {
        let from: Vec<_> = list
            .into_iter()
            .flat_map(|list| {
                list.connections
                    .iter()
                    .filter_map(|c| list.provider(&c.provider))
            })
            .filter(|info| info.agents_url.is_some())
            .collect();
        let (whose, at) = match from.as_slice() {
            [one] => (one.name.clone(), one.name.clone()),
            _ => ("cloud provider".into(), "your cloud provider".into()),
        };
        let mut on = format!(
            "New ones get your Claude Code and Codex sign-ins, GitHub and secrets from {at}."
        );
        if let [one] = from.as_slice()
            && let Some(hint) = &one.agents_hint
        {
            on = format!("{on} {hint}");
        }
        Self {
            title: format!("Start Cloud computers with my {whose} sign-ins"),
            on,
            off: format!(
                "New ones get nothing from your {whose} account. Sign in to agents on each one."
            ),
        }
    }
}

fn setting_row(
    theme: &Theme,
    first: bool,
    title: impl Into<SharedString>,
    note: AnyElement,
    control: AnyElement,
) -> gpui::Div {
    widgets::card_row(theme, first)
        .child(
            div()
                .flex_1()
                .min_w(px(160.0))
                .child(widgets::row_title(theme, title))
                .child(widgets::meta_line(theme, vec![note])),
        )
        .child(control)
}

#[cfg(test)]
#[path = "agent_use_tests.rs"]
mod tests;
