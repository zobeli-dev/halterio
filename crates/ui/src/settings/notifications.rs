//! Settings → Notifications: independently configurable session chimes plus
//! desktop banners on the same status transitions (`shell::on_state_changed`).
//!
//! The ShortcutsPage arrangement: the page holds a working copy, every flip
//! emits [`NotificationsEvent::Changed`], and the shell persists it. Nothing
//! here talks RPC — all preferences are device-local UI settings.

use gpui::{Context, EventEmitter, SharedString, Window, div, prelude::*, px};

use crate::icons;
use crate::popover;
use crate::settings::widgets;
use crate::theme::Theme;

#[derive(Debug, Clone)]
pub enum NotificationsEvent {
    /// A toggle flipped — persist the complete notification preference set.
    Changed {
        sound: bool,
        completion_sound: bool,
        input_sound: bool,
        attention_sound: bool,
        desktop: bool,
        background_only: bool,
        agent_updates: bool,
        dock_badge: bool,
        dock_bounce: bool,
        notch: bool,
    },
}

pub struct NotificationsPage {
    scroll: widgets::PageScroll,
    sound: bool,
    completion_sound: bool,
    input_sound: bool,
    attention_sound: bool,
    desktop: bool,
    background_only: bool,
    agent_updates: bool,
    dock_badge: bool,
    dock_bounce: bool,
    /// macOS: the pill at the notch while agents work.
    notch: bool,
    /// IM38: "When a notification fires" (it talks to the engine itself).
    hook: Option<gpui::Entity<super::notify_hook::NotifyHookCard>>,
}

impl EventEmitter<NotificationsEvent> for NotificationsPage {}

#[derive(Clone, Copy)]
enum NotificationPreference {
    Sound,
    CompletionSound,
    InputSound,
    AttentionSound,
    Desktop,
    BackgroundOnly,
    AgentUpdates,
    DockBadge,
    DockBounce,
    Notch,
}

fn is_switch_activation(key: &str, is_held: bool) -> bool {
    !is_held && matches!(key, "enter" | "space")
}

fn interactive_switch(
    element: gpui::Stateful<gpui::Div>,
    accent: gpui::Hsla,
    preference: NotificationPreference,
    cx: &mut Context<NotificationsPage>,
) -> gpui::Stateful<gpui::Div> {
    element
        .tab_index(0)
        .focus_visible(move |style| style.border_2().border_color(accent))
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| {
            this.toggle(preference, cx);
        }))
        .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
            if is_switch_activation(&event.keystroke.key, event.is_held) {
                cx.stop_propagation();
                this.toggle(preference, cx);
            }
        }))
}

impl NotificationsPage {
    pub fn new(
        sound: bool,
        completion_sound: bool,
        input_sound: bool,
        attention_sound: bool,
        desktop: bool,
        background_only: bool,
        agent_updates: bool,
        dock_badge: bool,
        dock_bounce: bool,
        notch: bool,
        _cx: &mut Context<Self>,
    ) -> Self {
        Self {
            scroll: widgets::PageScroll::default(),
            sound,
            completion_sound,
            input_sound,
            attention_sound,
            desktop,
            background_only,
            agent_updates,
            dock_badge,
            dock_bounce,
            notch,
            hook: None,
        }
    }

    /// Show the notification hook card (IM38) under Desktop.
    pub fn set_hook_card(&mut self, card: gpui::Entity<super::notify_hook::NotifyHookCard>) {
        self.hook = Some(card);
    }

    fn emit(&self, cx: &mut Context<Self>) {
        cx.emit(NotificationsEvent::Changed {
            sound: self.sound,
            completion_sound: self.completion_sound,
            input_sound: self.input_sound,
            attention_sound: self.attention_sound,
            desktop: self.desktop,
            background_only: self.background_only,
            agent_updates: self.agent_updates,
            dock_badge: self.dock_badge,
            dock_bounce: self.dock_bounce,
            notch: self.notch,
        });
    }

    fn toggle(&mut self, preference: NotificationPreference, cx: &mut Context<Self>) {
        let value = match preference {
            NotificationPreference::Sound => &mut self.sound,
            NotificationPreference::CompletionSound => &mut self.completion_sound,
            NotificationPreference::InputSound => &mut self.input_sound,
            NotificationPreference::AttentionSound => &mut self.attention_sound,
            NotificationPreference::Desktop => &mut self.desktop,
            NotificationPreference::BackgroundOnly => &mut self.background_only,
            NotificationPreference::AgentUpdates => &mut self.agent_updates,
            NotificationPreference::DockBadge => &mut self.dock_badge,
            NotificationPreference::DockBounce => &mut self.dock_bounce,
            NotificationPreference::Notch => &mut self.notch,
        };
        *value = !*value;
        self.emit(cx);
        cx.notify();
    }

    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
    }
}

impl popover::ScrollRailHost for NotificationsPage {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.scroll.rail_scroll()
    }
}

impl Render for NotificationsPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).for_settings_surface();
        let accent = theme.accent;
        let sound = self.sound;
        let completion_sound = self.completion_sound;
        let input_sound = self.input_sound;
        let attention_sound = self.attention_sound;
        let desktop = self.desktop;
        let background_only = self.background_only;
        let agent_updates = self.agent_updates;
        let dock_badge = self.dock_badge;
        let dock_bounce = self.dock_bounce;
        let notch = self.notch;
        let toggle = |id: &'static str, label: &'static str, enabled: bool, interactive: bool| {
            // Keep the visual inside its 56×40 activation target.
            // Disabled subordinate controls remain named switches in the
            // accessibility tree, but have no focus or input handlers.
            div()
                .id(id)
                .flex_none()
                .w(px(widgets::SWITCH_WIDTH))
                .h(px(40.0))
                .flex()
                .items_center()
                .justify_center()
                .role(gpui::Role::Switch)
                .aria_label(label)
                .aria_toggled(if enabled {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .when(!interactive, |el| {
                    el.aria_description("Unavailable while its parent setting is off")
                })
                .child(widgets::toggle_switch(&theme, enabled, id))
        };
        let card = widgets::section_card(&theme)
            .mt_0()
            .child(
                widgets::card_row(&theme, true)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.0))
                            .flex()
                            .flex_col()
                            .child(widgets::row_title(&theme, "Session sounds")),
                    )
                    .child(interactive_switch(
                        toggle("notifications-sound-toggle", "Session sounds", sound, true),
                        accent,
                        NotificationPreference::Sound,
                        cx,
                    )),
            )
            .child(
                widgets::card_row(&theme, false)
                    .when(!sound, |el| el.opacity(0.55))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.0))
                            .flex()
                            .flex_col()
                            .child(widgets::row_title(&theme, "Task completed")),
                    )
                    .child(
                        toggle(
                            "notifications-completion-sound-toggle",
                            "Task completed sound",
                            completion_sound,
                            sound,
                        )
                        .when(sound, |el| {
                            interactive_switch(
                                el,
                                accent,
                                NotificationPreference::CompletionSound,
                                cx,
                            )
                        }),
                    ),
            )
            .child(
                widgets::card_row(&theme, false)
                    .when(!sound, |el| el.opacity(0.55))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.0))
                            .flex()
                            .flex_col()
                            .child(widgets::row_title(&theme, "Input required")),
                    )
                    .child(
                        toggle(
                            "notifications-input-sound-toggle",
                            "Input required sound",
                            input_sound,
                            sound,
                        )
                        .when(sound, |el| {
                            interactive_switch(el, accent, NotificationPreference::InputSound, cx)
                        }),
                    ),
            )
            .child(
                widgets::card_row(&theme, false)
                    .when(!sound, |el| el.opacity(0.55))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.0))
                            .flex()
                            .flex_col()
                            .child(widgets::row_title(&theme, "Errors and disconnections")),
                    )
                    .child(
                        toggle(
                            "notifications-attention-sound-toggle",
                            "Errors and disconnections sound",
                            attention_sound,
                            sound,
                        )
                        .when(sound, |el| {
                            interactive_switch(
                                el,
                                accent,
                                NotificationPreference::AttentionSound,
                                cx,
                            )
                        }),
                    ),
            );
        let desktop_card = widgets::section_card(&theme)
            .mt_0()
            .child(
                widgets::card_row(&theme, true)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.0))
                            .flex()
                            .flex_col()
                            .child(widgets::row_title(&theme, "Desktop notifications")),
                    )
                    .child(interactive_switch(
                        toggle(
                            "notifications-desktop-toggle",
                            "Desktop notifications",
                            desktop,
                            true,
                        ),
                        accent,
                        NotificationPreference::Desktop,
                        cx,
                    )),
            )
            .child(
                widgets::card_row(&theme, false)
                    .when(!desktop, |el| el.opacity(0.55))
                    .child(widgets::row_tile(&theme, icons::REFRESH))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(widgets::row_title(&theme, "Agent updates"))
                            .child(widgets::meta_line(
                                &theme,
                                vec![
                                    div()
                                        .child(SharedString::from(
                                            "Show a banner and a sidebar pill when monitored agent CLIs have updates.",
                                        ))
                                        .into_any_element(),
                                ],
                            )),
                    )
                    .child(
                        toggle(
                            "notifications-agent-updates-toggle",
                            "Agent update notifications",
                            agent_updates,
                            desktop,
                        )
                        .when(desktop, |el| {
                            interactive_switch(el, accent, NotificationPreference::AgentUpdates, cx)
                        }),
                    ),
            )
            .child(
                // Sub-option of the banner row: dimmed + inert while banners
                // are off (the harnesses not-installed treatment).
                widgets::card_row(&theme, false)
                    .when(!desktop, |el| el.opacity(0.55))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.0))
                            .flex()
                            .flex_col()
                            .child(widgets::row_title(
                                &theme,
                                "Not for the session you’re viewing",
                            ))
                            .child(widgets::meta_line(
                                &theme,
                                vec![div()
                                    .child(SharedString::from(
                                        "Skip a session that’s open in Halterio while Halterio \
                                         is in front. Other sessions still notify.",
                                    ))
                                    .into_any_element()],
                            )),
                    )
                    .child(
                        toggle(
                            "notifications-background-toggle",
                            "Don’t notify for the session open in Halterio while it’s in front",
                            background_only,
                            desktop,
                        )
                        .when(desktop, |el| {
                            interactive_switch(
                                el,
                                accent,
                                NotificationPreference::BackgroundOnly,
                                cx,
                            )
                        }),
                    ),
            );

        let described_row = |title: &'static str, detail: &'static str| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(widgets::row_title(&theme, title))
                .child(widgets::meta_line(
                    &theme,
                    vec![div().child(SharedString::from(detail)).into_any_element()],
                ))
        };
        let dock_card = widgets::section_card(&theme)
            .mt_0()
            .child(
                widgets::card_row(&theme, true)
                    .child(described_row(
                        "Needs you count",
                        "Show how many sessions need you on the app icon.",
                    ))
                    .child(interactive_switch(
                        toggle(
                            "notifications-dock-badge-toggle",
                            "Needs you count on the app icon",
                            dock_badge,
                            true,
                        ),
                        accent,
                        NotificationPreference::DockBadge,
                        cx,
                    )),
            )
            .when(cfg!(target_os = "macos"), |card| {
                card.child(
                    widgets::card_row(&theme, false)
                        .child(described_row(
                            "Bounce for questions",
                            "Bounce the Dock icon once when a session asks you something \
                             while Halterio is in the background.",
                        ))
                        .child(interactive_switch(
                            toggle(
                                "notifications-dock-bounce-toggle",
                                "Bounce the Dock icon for questions",
                                dock_bounce,
                                true,
                            ),
                            accent,
                            NotificationPreference::DockBounce,
                            cx,
                        )),
                )
            });
        // macOS: the background engine's pill at the notch.
        let notch_card = widgets::section_card(&theme).mt_0().child(
            widgets::card_row(&theme, true)
                .child(described_row(
                    "Working at the notch",
                    "While agents work on this computer, show a small pill at the notch \
                     (the middle of the menu bar on other screens). Click it to open the session.",
                ))
                .child(interactive_switch(
                    toggle(
                        "notifications-notch-toggle",
                        "Show agents working at the notch",
                        notch,
                        true,
                    ),
                    accent,
                    NotificationPreference::Notch,
                    cx,
                )),
        );
        let dock_section = if cfg!(target_os = "macos") {
            "Dock"
        } else if cfg!(target_os = "windows") {
            "Taskbar"
        } else {
            "Launcher"
        };

        let scrollbar = popover::rail(self, "notifications-page-scrollbar", &theme, cx);
        div()
            .id("notifications-page-host")
            .relative()
            .size_full()
            .on_hover(cx.listener(Self::on_scroll_hovered))
            .child(
                crate::edge_fade::edge_faded(
                    16.0,
                    true,
                    true,
                    div()
                        .id("notifications-page")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll.scroll)
                        .child(
                            widgets::page_column()
                                .child(widgets::page_header(&theme, "Notifications", None))
                                .child(
                                    widgets::section(&theme, "Desktop", desktop_card).mt(px(24.0)),
                                )
                                .children(self.hook.clone())
                                .when(cfg!(target_os = "macos"), |el| {
                                    el.child(widgets::section(&theme, "Menu bar", notch_card))
                                })
                                // Only where the platform draws the count
                                // (no launcher on this Linux desktop does).
                                .when(crate::notify::badge_supported(), |el| {
                                    el.child(widgets::section(&theme, dock_section, dock_card))
                                })
                                .child(widgets::section(&theme, "Sounds", card)),
                        ),
                )
                .fade_overflow_y(&self.scroll.scroll),
            )
            .children(scrollbar)
    }
}

#[cfg(test)]
mod tests {
    use super::is_switch_activation;

    #[test]
    fn switches_accept_enter_or_space_once_per_press() {
        assert!(is_switch_activation("enter", false));
        assert!(is_switch_activation("space", false));
        assert!(!is_switch_activation("escape", false));
        assert!(!is_switch_activation("space", true));
    }
}
