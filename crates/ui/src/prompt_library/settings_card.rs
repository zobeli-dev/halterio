//! Settings → General → Prompt library: the switch (on by default) and
//! "Clear prompt history", which keeps starred prompts. Clearing takes a
//! second click to confirm, like the other destructive settings actions.

use gpui::{AnyElement, Context, div, prelude::*, px};

use crate::settings::widgets::{self, ActionTone};
use crate::settings::{SavePolicy, update as update_settings};
use crate::theme::Theme;

#[derive(Default)]
pub struct PromptLibraryCard {
    /// The first click on Clear happened; the next one clears.
    confirming: bool,
}

impl PromptLibraryCard {
    fn toggle(&mut self, cx: &mut Context<Self>) {
        update_settings(SavePolicy::Immediate, cx, |settings| {
            settings.prompt_library = !settings.prompt_library;
        });
        cx.notify();
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        if !self.confirming {
            self.confirming = true;
            cx.notify();
            return;
        }
        self.confirming = false;
        if let Some(store) = super::library(cx) {
            store.update(cx, |store, cx| store.clear(cx));
        }
        crate::toast::success(cx, "Prompt history cleared. Starred prompts stay.");
        cx.notify();
    }

    fn text(theme: &Theme, title: &'static str, copy: &'static str) -> gpui::Div {
        div()
            .flex_1()
            .min_w(px(160.0))
            .child(widgets::row_title(theme, title))
            .child(widgets::meta_line(
                theme,
                vec![div().child(copy).into_any_element()],
            ))
    }
}

impl Render for PromptLibraryCard {
    fn render(&mut self, _: &mut gpui::Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).for_settings_surface();
        let on = crate::settings::prompt_library_enabled(cx);
        let accent = theme.accent;
        let switch = div()
            .id("prompt-library-enabled")
            .debug_selector(|| "prompt-library-enabled".into())
            .flex_none()
            .w(px(widgets::SWITCH_WIDTH))
            .h(px(40.0))
            .flex()
            .items_center()
            .justify_center()
            .role(gpui::Role::Switch)
            .aria_label("Keep a prompt library")
            .aria_toggled(if on {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .tab_index(0)
            .focus_visible(move |style| style.border_2().border_color(accent))
            .cursor_pointer()
            .child(widgets::toggle_switch(&theme, on, "prompt-library-enabled"))
            .on_click(cx.listener(|card, _, _, cx| card.toggle(cx)))
            .on_key_down(cx.listener(|card, event: &gpui::KeyDownEvent, _, cx| {
                if !event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    cx.stop_propagation();
                    card.toggle(cx);
                }
            }));
        let (tone, label) = if self.confirming {
            (ActionTone::Danger, "Clear unstarred prompts")
        } else {
            (ActionTone::QuietDanger, "Clear prompt history")
        };
        let clear: AnyElement = widgets::text_action(&theme, tone, label)
            .id("prompt-library-clear")
            .debug_selector(|| "prompt-library-clear".into())
            .flex_none()
            .role(gpui::Role::Button)
            .aria_label(label)
            .on_click(cx.listener(|card, _, _, cx| card.clear(cx)))
            .on_mouse_down_out(cx.listener(|card, _, _, cx| {
                if card.confirming {
                    card.confirming = false;
                    cx.notify();
                }
            }))
            .into_any_element();
        let shortcut = crate::settings::badge_combo(
            crate::settings::current(cx)
                .keymap
                .get(crate::settings::ShortcutId::OpenPromptLibrary),
        );
        widgets::section(
            &theme,
            "Prompt library",
            widgets::section_card(&theme)
                .mt_0()
                .child(
                    widgets::card_row(&theme, true)
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(160.0))
                                .child(widgets::row_title(&theme, "Keep a prompt library"))
                                .child(widgets::meta_line(
                                    &theme,
                                    vec![
                                        div()
                                            .child(format!(
                                                "Prompts you send from this device, to search, \
                                                 star and use again ({shortcut} in the \
                                                 composer). They stay on this device."
                                            ))
                                            .into_any_element(),
                                    ],
                                )),
                        )
                        .child(switch),
                )
                .child(
                    widgets::card_row(&theme, false)
                        .child(Self::text(
                            &theme,
                            "Clear prompt history",
                            "Removes every prompt in the library except the starred ones.",
                        ))
                        .child(clear),
                ),
        )
    }
}
