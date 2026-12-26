//! The sidebar footer's agent-update pill: a download glyph and the mark of
//! each agent with an update. It opens an upward menu listing every update by
//! device; Home's canvas carries no update notice.

use super::*;
use halterio_proto::{
    HarnessId, HarnessUpdateFailureKind, HarnessUpdatePhase as Phase, HarnessUpdateStatus,
};

pub(super) fn versionless_notification_key(device: &str, harness: HarnessId) -> String {
    format!("{device}:{harness:?}:versionless")
}

pub(super) fn notification_key(device: &str, status: &HarnessUpdateStatus) -> Option<String> {
    if status.phase != Phase::Available {
        return None;
    }
    Some(match status.latest_version.as_deref() {
        Some(version) => format!("{device}:{:?}:{version}", status.harness),
        None => versionless_notification_key(device, status.harness),
    })
}

/// The `sidebar_hidden_items` key for this pill (⋯ → Show → Harness updates).
pub(super) const HARNESS_UPDATES_KEY: &str = "harness-updates";

const PILL_HEIGHT: f32 = SIDEBAR_FOOTER_BUTTON_SIZE;
const AVATAR_SIZE: f32 = 22.0;
const AVATAR_STEP: f32 = 15.0;
const PILL_PAD_LEFT: f32 = 9.0;
const PILL_PAD_RIGHT: f32 = 3.0;
const PILL_GAP: f32 = 7.0;
/// The widest glyph the pill shows (the download arrow).
const PILL_GLYPH: f32 = 15.0;
/// Room the account name keeps in the footer: the pill drops its agent marks
/// (glyph only) before the name shrinks below this.
pub(super) const FOOTER_NAME_MIN: f32 = 80.0;
const MAX_MARKS: usize = 2;
const ROW_HEIGHT: f32 = 56.0;
const MAX_VISIBLE_ROWS: f32 = 4.5;
const MENU_MAX_WIDTH: f32 = 340.0;

#[derive(Default)]
pub(super) struct DeviceUpdates {
    online: bool,
    connected: bool,
    statuses: Vec<HarnessUpdateStatus>,
    watch: Option<Task<()>>,
}

#[derive(Clone)]
struct UpdateRow {
    device_id: String,
    device_name: String,
    connected: bool,
    status: HarnessUpdateStatus,
}

// Reconcile presence without throwing away a disconnected device's last known
// updates. Removed/unsupported devices leave the inventory entirely.
fn reconcile_devices(
    devices: &mut std::collections::BTreeMap<String, DeviceUpdates>,
    desired: &std::collections::BTreeMap<String, bool>,
) -> Vec<String> {
    devices.retain(|id, _| desired.contains_key(id));
    let mut start = Vec::new();
    for (id, online) in desired {
        let updates = devices.entry(id.clone()).or_default();
        updates.online = *online;
        if !online {
            updates.watch = None;
            updates.connected = false;
        } else if updates.watch.is_none() {
            start.push(id.clone());
        }
    }
    start
}

fn visible_rows(
    devices: &std::collections::BTreeMap<String, DeviceUpdates>,
    device_name: impl Fn(&str) -> String,
) -> Vec<UpdateRow> {
    devices
        .iter()
        .flat_map(|(id, updates)| {
            let name = device_name(id);
            updates
                .statuses
                .iter()
                .filter(|status| status.show_update_notice())
                .map(move |status| UpdateRow {
                    device_id: id.clone(),
                    device_name: name.clone(),
                    connected: updates.online && updates.connected,
                    status: status.clone(),
                })
        })
        .collect()
}

fn agent_name(harness: HarnessId) -> &'static str {
    match harness {
        HarnessId::ClaudeCode => "Claude Code",
        HarnessId::Codex => "Codex",
        HarnessId::Cursor => "Cursor",
        HarnessId::Devin => "Devin",
        HarnessId::Grok => "Grok",
        HarnessId::Hermes => "Hermes",
        HarnessId::Pi => "Pi",
        HarnessId::Opencode => "OpenCode",
        HarnessId::Antigravity => "Antigravity",
        HarnessId::Copilot => "Copilot",
        HarnessId::OhMyPi => "oh-my-pi",
        HarnessId::Mock => "Mock",
    }
}

fn active(status: &HarnessUpdateStatus) -> bool {
    matches!(
        status.phase,
        Phase::WaitingForIdle
            | Phase::Preparing
            | Phase::Downloading
            | Phase::Installing
            | Phase::Verifying
    )
}

fn action(status: &HarnessUpdateStatus) -> Option<(&'static str, Option<&'static str>)> {
    match status.phase {
        Phase::Available if status.can_apply => {
            Some(("Update", Some(methods::APPLY_HARNESS_UPDATE)))
        }
        Phase::Available => Some(("View steps", None)),
        Phase::WaitingForIdle | Phase::Preparing | Phase::Downloading => {
            Some(("Cancel", Some(methods::CANCEL_HARNESS_UPDATE)))
        }
        Phase::Failed if status.can_apply && install_failed(status) => {
            Some(("Retry update", Some(methods::APPLY_HARNESS_UPDATE)))
        }
        Phase::Failed => Some(("Check again", Some(methods::CHECK_HARNESS_UPDATES))),
        _ => None,
    }
}

/// The update itself failed (not a check): its release is still known.
fn install_failed(status: &HarnessUpdateStatus) -> bool {
    status
        .error
        .as_ref()
        .is_some_and(|error| error.kind == HarnessUpdateFailureKind::Install)
}

fn detail(status: &HarnessUpdateStatus) -> String {
    match status.phase {
        Phase::Available => match (&status.installed_version, &status.latest_version) {
            (Some(installed), Some(latest)) => format!("{installed} → {latest}"),
            (_, Some(latest)) => format!("Version {latest} available"),
            _ => "Update available".into(),
        },
        Phase::WaitingForIdle => "Waiting for the current run".into(),
        Phase::Preparing => "Preparing update…".into(),
        Phase::Downloading => status
            .progress
            .as_ref()
            .and_then(|p| p.message.clone())
            .unwrap_or_else(|| "Downloading…".into()),
        Phase::Installing => "Installing…".into(),
        Phase::Verifying => "Verifying installation…".into(),
        Phase::Updated => status
            .installed_version
            .as_ref()
            .map(|v| format!("Updated to {v}"))
            .unwrap_or_else(|| "Updated".into()),
        Phase::Failed => status
            .error
            .as_ref()
            .map(|e| e.message.clone())
            .unwrap_or_else(|| {
                if install_failed(status) {
                    "Update failed".into()
                } else {
                    "Couldn’t check for updates".into()
                }
            }),
        _ => "Checking for updates…".into(),
    }
}

/// One avatar per agent, in registry order, even when it updates on several
/// devices. A phase change must not reshuffle the overlapping circles.
fn avatar_harnesses(rows: &[UpdateRow]) -> Vec<HarnessId> {
    let mut harnesses = Vec::new();
    for row in rows {
        if !harnesses.contains(&row.status.harness) {
            harnesses.push(row.status.harness);
        }
    }
    harnesses
}

/// What each pill circle shows: an agent's mark, or "…" for the agents past
/// [`MAX_MARKS`].
#[derive(Debug, PartialEq)]
enum Avatar {
    Agent(HarnessId),
    More,
}

/// Up to two marks; a third agent or more folds into a trailing "…".
fn avatars(harnesses: &[HarnessId]) -> Vec<Avatar> {
    let mut avatars: Vec<_> = harnesses
        .iter()
        .take(MAX_MARKS)
        .map(|harness| Avatar::Agent(*harness))
        .collect();
    if harnesses.len() > MAX_MARKS {
        avatars.push(Avatar::More);
    }
    avatars
}

fn stack_width(marks: usize) -> f32 {
    AVATAR_SIZE + AVATAR_STEP * marks.saturating_sub(1) as f32
}

/// Whether the footer row (`row_width`: the sidebar inside its padding) can
/// show the pill with `marks` agent marks and still give the account name
/// [`FOOTER_NAME_MIN`]. The row: the account button (padding, avatar, gap,
/// name), the row gap, then usage, settings and the pill with their gaps.
pub(super) fn footer_marks_fit(row_width: f32, marks: usize) -> bool {
    let account_chrome = 2.0 * Theme::SPACE_SM + SIDEBAR_FOOTER_AVATAR_SIZE + Theme::SPACE_SM;
    let actions = 2.0 * SIDEBAR_FOOTER_BUTTON_SIZE + 2.0 + 2.0 + 4.0;
    let pill = PILL_PAD_LEFT + PILL_GLYPH + PILL_GAP + stack_width(marks) + PILL_PAD_RIGHT + 2.0;
    row_width - account_chrome - 4.0 - actions - pill >= FOOTER_NAME_MIN
}

fn avatar_stack(harnesses: &[HarnessId], theme: &Theme) -> gpui::Div {
    let avatars = avatars(harnesses);
    let width = stack_width(avatars.len());
    let fill = crate::theme::flatten(theme.input_glass_bg(), theme.bg);
    let ring = crate::theme::composer_surface_border(theme);
    div()
        .relative()
        .flex_none()
        .w(px(width))
        .h(px(AVATAR_SIZE))
        // Later circles paint over earlier ones, like a facepile.
        .children(avatars.into_iter().enumerate().map(|(index, avatar)| {
            let (glyph, tint) = match avatar {
                Avatar::Agent(harness) => crate::pickers::harness_brand_icon(harness),
                Avatar::More => (icons::MORE_HORIZONTAL, None),
            };
            div()
                .absolute()
                .left(px(index as f32 * AVATAR_STEP))
                .top_0()
                .size(px(AVATAR_SIZE))
                .rounded_full()
                .bg(fill)
                .border_1()
                .border_color(ring)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    icon(glyph)
                        .size(px(13.0))
                        .text_color(tint.unwrap_or(theme.text)),
                )
        }))
}

impl Shell {
    pub(super) fn close_harness_update_menu(&mut self, cx: &mut Context<Self>) {
        if self.harness_update_menu.begin_close() {
            popover::reap_popup(cx, |shell: &mut Self| &mut shell.harness_update_menu);
            cx.notify();
        }
    }

    fn open_harness_update_steps(&mut self, device: String, cx: &mut Context<Self>) {
        let target = (self.state.read(cx).local_device_id.as_deref() != Some(device.as_str()))
            .then_some(device);
        self.close_harness_update_menu(cx);
        self.open_settings(SettingsSection::Harnesses, cx);
        let page = cx.new(|cx| HarnessesPage::new(self.state.clone(), cx));
        page.update(cx, |page, cx| page.set_target_device(target, cx));
        self.harnesses_page = Some(page);
    }

    fn render_harness_update_action(
        &mut self,
        row: &UpdateRow,
        interactive: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let status = &row.status;
        let device = row.device_id.clone();
        let key_device = device.clone();
        let (label, method) = action(status)?;
        let theme = Theme::of(cx).for_settings_surface();
        let harness = status.harness;
        // The settings/details link is local UI and remains usable offline.
        let available = method.is_none() || row.connected;
        let enabled = interactive && available;
        let primary = method == Some(methods::APPLY_HARNESS_UPDATE);
        Some(
            div()
                .id(SharedString::from(format!(
                    "harness-update-action-{device}-{harness:?}"
                )))
                .h(px(26.0))
                .px(px(9.0))
                .flex_none()
                .rounded_full()
                .border_1()
                .border_color(gpui::transparent_black())
                .flex()
                .items_center()
                .justify_center()
                .text_size(crate::typography::ui_rems(11.5))
                .font_weight(gpui::FontWeight::MEDIUM)
                .bg(if primary {
                    theme.text
                } else {
                    theme.element_hover
                })
                .text_color(if primary {
                    theme.on_solid
                } else {
                    theme.text_muted
                })
                .opacity(if available { 1.0 } else { 0.45 })
                .role(gpui::Role::Button)
                .aria_label(format!(
                    "{label} · {} · {}",
                    agent_name(harness),
                    row.device_name
                ))
                .tab_index(if enabled { 0 } else { -1 })
                .focus_visible(move |el| el.border_color(theme.accent))
                .when(enabled, |button| {
                    button
                        .cursor_pointer()
                        .hover(|el| el.opacity(0.85))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(method) = method {
                                this.run_harness_update_action(device.clone(), method, harness, cx);
                            } else {
                                this.open_harness_update_steps(device.clone(), cx);
                            }
                        }))
                        .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                cx.stop_propagation();
                                if let Some(method) = method {
                                    this.run_harness_update_action(
                                        key_device.clone(),
                                        method,
                                        harness,
                                        cx,
                                    );
                                } else {
                                    this.open_harness_update_steps(key_device.clone(), cx);
                                }
                            }
                        }))
                })
                .child(label)
                .into_any_element(),
        )
    }

    /// The footer pill: `None` while no agent has an update to show, while
    /// the user hid it from the sidebar's View menu, or while Settings →
    /// Notifications → Agent updates is off. Hiding it from the View menu
    /// keeps the update banners: they read app state, not this pill. In a
    /// footer row (`row_width`) too narrow for its agent marks, it shows the
    /// glyph alone so the account name keeps its room.
    pub(super) fn render_harness_update_pill(
        &mut self,
        row_width: f32,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.refresh_harness_update_watch(cx);
        if !self.settings.agent_update_notifications
            || !self.sidebar_item_shown(HARNESS_UPDATES_KEY)
        {
            self.harness_update_menu = popover::Popup::default();
            return None;
        }
        let rows = visible_rows(&self.harness_update_devices, |id| {
            self.state.read(cx).device_name(id).unwrap_or(id).to_owned()
        });
        if rows.is_empty() {
            self.harness_update_menu = popover::Popup::default();
            return None;
        }
        let open = self.harness_update_menu.is_open();
        let all_updated = rows.iter().all(|row| row.status.phase == Phase::Updated);
        let glyph = if rows.iter().any(|row| row.connected && active(&row.status)) {
            crate::loaders::ring_spinner("sidebar-agent-update-activity", 13.0, theme.text_muted)
                .into_any_element()
        } else if all_updated {
            icon(icons::CHECK)
                .size(px(14.0))
                .text_color(theme.success)
                .into_any_element()
        } else if rows.iter().any(|row| row.status.phase == Phase::Failed) {
            icon(icons::DANGER_TRIANGLE)
                .size(px(14.0))
                .text_color(theme.danger)
                .into_any_element()
        } else {
            icon(icons::DOWNLOAD)
                .size(px(15.0))
                .text_color(if open {
                    theme.text
                } else {
                    motion::hover_blend("harness-update-pill", theme.text_muted, theme.text)
                })
                .into_any_element()
        };
        let plural = if rows.len() == 1 { "" } else { "s" };
        let summary = if all_updated {
            format!("{} agent{plural} updated", rows.len())
        } else {
            format!("{} agent update{plural}", rows.len())
        };
        let marks = avatar_harnesses(&rows);
        let compact = !footer_marks_fit(row_width, avatars(&marks).len());
        let mut pill = div()
            .id("harness-update-pill")
            .debug_selector(|| "harness-update-pill".into())
            .relative()
            .flex_none()
            .h(px(PILL_HEIGHT))
            .when(compact, |el| el.w(px(PILL_HEIGHT)).justify_center())
            .when(!compact, |el| {
                el.pl(px(PILL_PAD_LEFT)).pr(px(PILL_PAD_RIGHT))
            })
            .rounded_full()
            .border_1()
            .border_color(theme.border.opacity(0.7))
            .bg(if open {
                theme.glass_hover()
            } else {
                motion::hover_blend(
                    "harness-update-pill",
                    theme.glass_hover().opacity(0.0),
                    theme.glass_hover(),
                )
            })
            .on_hover(motion::hover_listener("harness-update-pill"))
            .flex()
            .items_center()
            .gap(px(PILL_GAP))
            .cursor_pointer()
            .role(gpui::Role::Button)
            .aria_label(summary.clone())
            .aria_expanded(open)
            .tab_index(0)
            .focus_visible(|s| s.border_color(theme.accent))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.harness_update_menu.note_trigger_press()),
            )
            .on_click(cx.listener(|this, _, _, cx| this.toggle_harness_update_menu(cx)))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    cx.stop_propagation();
                    this.toggle_harness_update_menu(cx);
                }
            }))
            .when(!open, |el| {
                el.tooltip(crate::settings::widgets::text_tooltip_above(summary.clone()))
            })
            .child(glyph)
            .when(!compact, |el| el.child(avatar_stack(&marks, theme)));
        if self.harness_update_menu.get().is_some() {
            let closing = self.harness_update_menu.closing_since();
            let menu = self.render_harness_update_menu(&rows, summary, cx);
            pill = pill.child(popover::anchored_menu_above_end(
                "harness-update-popover",
                menu,
                closing,
            ));
        }
        Some(pill.into_any_element())
    }

    fn toggle_harness_update_menu(&mut self, cx: &mut Context<Self>) {
        // A press that found the menu open closes it (the card's
        // mouse-down-out already began the close) — never reopen.
        if self.harness_update_menu.take_press_was_open() || self.harness_update_menu.is_open() {
            self.close_harness_update_menu(cx);
        } else {
            self.harness_update_scroll.reset();
            self.harness_update_menu.open(());
        }
        cx.notify();
    }

    fn render_harness_update_menu(
        &mut self,
        rows: &[UpdateRow],
        summary: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::of(cx).for_popup();
        let interactive = self.harness_update_menu.is_open();
        let show_device = rows
            .iter()
            .map(|row| &row.device_id)
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            > 1;
        let row_elements: Vec<_> = rows
            .iter()
            .enumerate()
            .map(|(index, row)| {
                self.render_harness_update_row(index, row, show_device, interactive, cx)
            })
            .collect();
        let list_height = ROW_HEIGHT * (rows.len() as f32).min(MAX_VISIBLE_ROWS);
        let rail = settings::widgets::rail(
            &mut self.harness_update_scroll,
            "harness-update-scrollbar",
            &theme,
            cx,
            |shell| &mut shell.harness_update_scroll,
        );
        let list =
            popover::menu_scroll_list("harness-update-list", &self.harness_update_scroll.scroll)
                .h(px(list_height))
                .flex()
                .flex_col()
                .children(row_elements);
        let list = popover::menu_scroll_host("harness-update-list-host")
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if this.harness_update_scroll.set_list_hovered(*hovered) {
                    cx.notify();
                }
            }))
            .child(popover::faded_menu_list(
                &self.harness_update_scroll.scroll,
                list,
            ))
            .children(rail);
        let width = (self.sidebar_content_width() - 2.0 * Theme::SPACE_SM).min(MENU_MAX_WIDTH);
        popover::popover_card(&theme)
            .w(px(width))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_harness_update_menu(cx)))
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(8.0))
                    .pt(px(6.0))
                    .pb(px(2.0))
                    .text_size(crate::typography::ui_rems(11.0))
                    .text_color(theme.text_muted)
                    .truncate()
                    .child(summary),
            )
            .child(list)
            .into_any_element()
    }

    fn render_harness_update_row(
        &mut self,
        index: usize,
        row: &UpdateRow,
        show_device: bool,
        interactive: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::of(cx).for_popup();
        let status = &row.status;
        let (mark, tint) = crate::pickers::harness_brand_icon(status.harness);
        let label = if row.connected {
            detail(status)
        } else {
            "Disconnected · reconnect to update".into()
        };
        let extra = status
            .error
            .as_ref()
            .map(|e| e.message.clone())
            .or_else(|| status.manual_command.clone())
            .unwrap_or_else(|| label.clone());
        let tooltip: SharedString = format!(
            "{} · {}\n{extra}",
            agent_name(status.harness),
            row.device_name
        )
        .into();
        let row_action = self.render_harness_update_action(row, interactive, cx);
        div()
            .id(SharedString::from(format!(
                "harness-update-row-{}-{:?}",
                row.device_id, status.harness
            )))
            .relative()
            .h(px(ROW_HEIGHT))
            .flex_none()
            .px(px(8.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .when(index > 0, |el| {
                el.child(
                    div()
                        .absolute()
                        .top_0()
                        .left(px(38.0))
                        .right(px(8.0))
                        .h(px(1.0))
                        .bg(settings::widgets::row_divider(&theme)),
                )
            })
            .child(
                icon(mark)
                    .size(px(20.0))
                    .flex_none()
                    .text_color(tint.unwrap_or(theme.text_muted)),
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
                            .text_size(crate::typography::ui_rems(12.0))
                            .line_height(crate::typography::ui_rems(16.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .truncate()
                            .child(if show_device {
                                format!("{} · {}", agent_name(status.harness), row.device_name)
                            } else {
                                agent_name(status.harness).to_owned()
                            }),
                    )
                    .child(
                        div()
                            .text_size(crate::typography::ui_rems(11.0))
                            .line_height(crate::typography::ui_rems(14.0))
                            .text_color(if status.phase == Phase::Failed {
                                theme.danger
                            } else {
                                theme.text_muted
                            })
                            .truncate()
                            .child(label),
                    ),
            )
            .when(status.phase == Phase::Updated, |el| {
                el.child(icon(icons::CHECK).size(px(14.0)).text_color(theme.success))
            })
            .when(row.connected && active(status), |el| {
                el.child(crate::loaders::ring_spinner(
                    SharedString::from(format!(
                        "harness-update-row-spinner-{}-{:?}",
                        row.device_id, status.harness
                    )),
                    14.0,
                    theme.text_muted,
                ))
            })
            .children(row_action)
            .tooltip(move |_, cx| {
                cx.new(|_| SurfaceTabTooltip {
                    text: tooltip.clone(),
                })
                .into()
            })
            .into_any_element()
    }

    pub(super) fn refresh_harness_update_watch(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        if !matches!(state.connection, ConnectionStatus::Ready) {
            self.harness_update_devices.clear();
            self.harness_update_menu = popover::Popup::default();
            return;
        }
        let Some(engine) = state.engine().cloned() else {
            return;
        };
        // Include the connected engine before its registry row arrives. Selection
        // of a chat, project, or composer host must not affect this inventory.
        let devices: std::collections::BTreeMap<_, _> = state
            .devices
            .iter()
            .map(|device| device.id.clone())
            .chain(std::iter::once(engine.engine_info().device_id.clone()))
            .filter(|id| state.device_supports(id, halterio_proto::capabilities::HARNESS_UPDATES_V1))
            .map(|id| {
                let online = state.device_online(&id, Utc::now());
                (id, online)
            })
            .collect();
        for device in reconcile_devices(&mut self.harness_update_devices, &devices) {
            let updates = self.harness_update_devices.get_mut(&device).unwrap();
            let engine = engine.clone();
            updates.watch = Some(cx.spawn(async move |this, cx| {
                let mut retry = 1;
                loop {
                    let result = engine
                        .client()
                        .subscribe_checked(
                            methods::WATCH_HARNESS_UPDATES,
                            serde_json::json!({ "targetDeviceId": device }),
                        )
                        .await;
                    if let Ok(mut stream) = result {
                        while let Some(value) = stream.recv().await {
                            let Ok(rows) = serde_json::from_value(value) else {
                                break;
                            };
                            if this
                                .update(cx, |shell, cx| {
                                    let Some(updates) =
                                        shell.harness_update_devices.get_mut(&device)
                                    else {
                                        return;
                                    };
                                    updates.statuses = rows;
                                    updates.connected = true;
                                    cx.notify();
                                })
                                .is_err()
                            {
                                return;
                            }
                            retry = 1;
                        }
                    }
                    if this
                        .update(cx, |shell, cx| {
                            if let Some(updates) = shell.harness_update_devices.get_mut(&device) {
                                updates.connected = false;
                                cx.notify();
                            }
                        })
                        .is_err()
                    {
                        return;
                    }
                    cx.background_executor()
                        .timer(Duration::from_secs(retry))
                        .await;
                    retry = (retry * 2).min(15);
                }
            }));
        }
    }

    fn run_harness_update_action(
        &mut self,
        device: String,
        method: &'static str,
        harness: HarnessId,
        cx: &mut Context<Self>,
    ) {
        let state = self.state.read(cx);
        let Some(engine) = state.engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        if !self
            .harness_update_devices
            .get(&device)
            .is_some_and(|updates| updates.online && updates.connected)
            || !state.device_online(&device, Utc::now())
            || !state.device_supports(&device, halterio_proto::capabilities::HARNESS_UPDATES_V1)
        {
            return;
        }
        let params = serde_json::json!({ "harness": harness, "targetDeviceId": device });
        // Each request owns its lifetime: acting on a second device must not
        // cancel the first device's RPC. Progress comes from independent watches.
        cx.spawn(async move |this, cx| {
            let result = engine.client().call(method, params).await;
            this.update(cx, |shell, cx| {
                if let Err(error) = result
                    && !matches!(&error, halterio_rpc::RpcError::Failed(message)
                        if method == methods::APPLY_HARNESS_UPDATE && message == "update cancelled")
                {
                    shell.show_notice(
                        crate::toast::ToastKind::Error,
                        crate::user_error::rpc(&format!("update the agent on {device}"), &error),
                        cx,
                    );
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

/// Sidebar fixture hooks: seed a device's agent updates without an engine.
#[cfg(any(test, feature = "project-palette-fixture"))]
impl Shell {
    pub fn fixture_harness_updates(
        &mut self,
        device: &str,
        statuses: Vec<HarnessUpdateStatus>,
        open_menu: bool,
    ) {
        let updates = self
            .harness_update_devices
            .entry(device.to_owned())
            .or_default();
        updates.online = true;
        updates.connected = true;
        updates.statuses = statuses;
        if open_menu {
            self.harness_update_menu.open(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn status(phase: Phase) -> HarnessUpdateStatus {
        HarnessUpdateStatus {
            harness: HarnessId::Codex,
            installed_version: Some("1.0".into()),
            latest_version: Some("2.0".into()),
            channel: None,
            source: Default::default(),
            policy: Default::default(),
            phase,
            progress: None,
            checked_at: None,
            error: None,
            can_apply: true,
            manual_command: None,
        }
    }

    fn device(phase: Phase) -> DeviceUpdates {
        DeviceUpdates {
            online: true,
            connected: true,
            statuses: vec![status(phase)],
            watch: None,
        }
    }

    #[test]
    fn same_agent_on_two_hosts_keeps_both_identities_and_progress() {
        let mut devices = BTreeMap::from([
            ("desktop".into(), device(Phase::Available)),
            ("laptop".into(), device(Phase::Installing)),
        ]);
        let rows = visible_rows(&devices, |id| format!("My {id}"));
        assert_eq!(rows.len(), 2);
        assert_eq!(
            (&*rows[0].device_id, &*rows[0].device_name),
            ("desktop", "My desktop")
        );
        assert_eq!(
            (&*rows[1].device_id, &*rows[1].device_name),
            ("laptop", "My laptop")
        );
        assert_eq!(action(&rows[0].status).unwrap().0, "Update");
        assert!(action(&rows[1].status).is_none());
        assert!(active(&rows[1].status));

        // A phase transition must not move the clicked device's row.
        devices.get_mut("desktop").unwrap().statuses[0].phase = Phase::Downloading;
        devices.get_mut("laptop").unwrap().statuses[0].phase = Phase::Updated;
        let rows = visible_rows(&devices, str::to_owned);
        assert_eq!(
            rows.iter()
                .map(|r| r.device_id.as_str())
                .collect::<Vec<_>>(),
            ["desktop", "laptop"]
        );
        assert_eq!(action(&rows[0].status).unwrap().0, "Cancel");
        assert_eq!(rows[1].status.phase, Phase::Updated);
    }

    #[test]
    fn disconnect_retains_notice_but_reconnect_waits_for_fresh_status() {
        let mut devices = BTreeMap::from([("laptop".into(), device(Phase::Available))]);
        assert!(
            reconcile_devices(&mut devices, &BTreeMap::from([("laptop".into(), false)])).is_empty()
        );
        let rows = visible_rows(&devices, str::to_owned);
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].connected);
        assert_eq!(rows[0].status.phase, Phase::Available);

        assert_eq!(
            reconcile_devices(&mut devices, &BTreeMap::from([("laptop".into(), true)])),
            ["laptop"]
        );
        assert!(!visible_rows(&devices, str::to_owned)[0].connected);
        devices.get_mut("laptop").unwrap().connected = true;
        assert!(visible_rows(&devices, str::to_owned)[0].connected);
    }

    #[test]
    fn presence_changes_only_restart_the_affected_host() {
        let mut devices = BTreeMap::from([
            ("desktop".into(), device(Phase::Available)),
            ("laptop".into(), device(Phase::Available)),
        ]);
        for updates in devices.values_mut() {
            updates.watch = Some(Task::ready(()));
        }
        let mut desired = BTreeMap::from([("desktop".into(), true), ("laptop".into(), true)]);
        assert!(reconcile_devices(&mut devices, &desired).is_empty());
        desired.insert("laptop".into(), false);
        assert!(reconcile_devices(&mut devices, &desired).is_empty());
        assert!(devices["desktop"].watch.is_some());
        assert!(devices["desktop"].connected);
        assert!(devices["laptop"].watch.is_none());
        desired.insert("laptop".into(), true);
        assert_eq!(reconcile_devices(&mut devices, &desired), ["laptop"]);
    }

    #[test]
    fn pill_shows_two_marks_then_folds_the_rest_into_more() {
        use HarnessId::{ClaudeCode, Codex, Cursor};
        assert_eq!(avatars(&[Codex]), [Avatar::Agent(Codex)]);
        assert_eq!(
            avatars(&[Codex, ClaudeCode]),
            [Avatar::Agent(Codex), Avatar::Agent(ClaudeCode)]
        );
        assert_eq!(
            avatars(&[Codex, ClaudeCode, Cursor]),
            [Avatar::Agent(Codex), Avatar::Agent(ClaudeCode), Avatar::More]
        );
    }

    #[test]
    fn inventory_removes_departed_hosts_and_hides_current_agents() {
        let mut devices = BTreeMap::from([
            ("removed".into(), device(Phase::Available)),
            ("current".into(), device(Phase::Current)),
        ]);
        let start = reconcile_devices(
            &mut devices,
            &BTreeMap::from([
                ("current".into(), true),
                ("new".into(), true),
                ("offline".into(), false),
            ]),
        );
        assert_eq!(start, ["current", "new"]);
        assert!(!devices.contains_key("removed"));
        assert!(visible_rows(&devices, str::to_owned).is_empty());
        devices.get_mut("new").unwrap().statuses = vec![status(Phase::Available)];
        devices.get_mut("new").unwrap().connected = true;
        let rows = visible_rows(&devices, str::to_owned);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].device_id, "new");
    }
}
