//! Settings → General → Side chats: whether side chats an agent started
//! report back to their parent agent (Phase 7 O3), how deep side chats may
//! go, and how many one chat tree runs at once (O7;
//! docs/design/agent-orchestration.md §4), and what happens when a session
//! asks for a level its agent can't hold here (DAN-118). Device-local: the
//! engine and the Halterio MCP server on this device read
//! `sideChatsReportBack`, `orchestration` and `unheldAccess` from
//! `ui-settings.json` when a report is due, a chat is created or a run
//! starts, so a change applies to the next one.

use gpui::{AnyElement, Context, div, prelude::*, px};

use crate::settings::{SavePolicy, UnheldAccess, widgets};
use crate::theme::Theme;

/// `orchestration.maxDepth` choices.
const DEPTH_CHOICES: [u32; 3] = [1, 2, 3];
/// `orchestration.maxLiveChildren` choices.
const LIVE_CHOICES: [u32; 5] = [2, 4, 8, 16, 32];

fn depth_label(depth: u32) -> String {
    match depth {
        1 => "1 level".to_owned(),
        n => format!("{n} levels"),
    }
}

#[derive(Default)]
pub struct SideChatsCard {
    depth_select: widgets::SelectState,
    live_select: widgets::SelectState,
    unheld_select: widgets::SelectState,
}

impl SideChatsCard {
    fn toggle(&mut self, cx: &mut Context<Self>) {
        crate::settings::update(SavePolicy::Immediate, cx, |settings| {
            settings.side_chats_report_back = !settings.side_chats_report_back;
        });
        cx.notify();
    }

    fn set_depth(&mut self, depth: u32, cx: &mut Context<Self>) {
        crate::settings::update(SavePolicy::Immediate, cx, |settings| {
            settings.orchestration.max_depth = depth;
        });
        cx.notify();
    }

    fn set_live(&mut self, live: u32, cx: &mut Context<Self>) {
        crate::settings::update(SavePolicy::Immediate, cx, |settings| {
            settings.orchestration.max_live_children = live;
        });
        cx.notify();
    }

    fn set_unheld(&mut self, choice: UnheldAccess, cx: &mut Context<Self>) {
        crate::settings::update(SavePolicy::Immediate, cx, |settings| {
            settings.unheld_access = choice;
        });
        cx.notify();
    }

    fn row(
        theme: &Theme,
        title: &'static str,
        copy: &'static str,
        control: AnyElement,
    ) -> gpui::Div {
        widgets::card_row(theme, false)
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.0))
                    .child(widgets::row_title(theme, title))
                    .child(widgets::meta_line(
                        theme,
                        vec![div().child(copy).into_any_element()],
                    )),
            )
            .child(control)
    }
}

impl Render for SideChatsCard {
    fn render(&mut self, _: &mut gpui::Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).for_settings_surface();
        let settings = crate::settings::current(cx);
        let on = settings.side_chats_report_back;
        let limits = settings.orchestration.clamped();
        // A value set by hand outside the choices shows as the nearest one.
        let nearest = |choices: &[u32], value: u32| {
            choices
                .iter()
                .enumerate()
                .min_by_key(|(_, choice)| choice.abs_diff(value))
                .map_or(0, |(ix, _)| ix)
        };
        let depth = widgets::select(
            "side-chats-depth",
            "How deep side chats go",
            &theme,
            |card: &mut Self| &mut card.depth_select,
        )
        .options(
            DEPTH_CHOICES
                .into_iter()
                .map(|depth| widgets::SelectOption::new(depth_label(depth))),
            nearest(&DEPTH_CHOICES, limits.max_depth),
        )
        .width(112.0)
        .on_select(|card, ix, _, cx| card.set_depth(DEPTH_CHOICES[ix], cx))
        .render(&self.depth_select, cx)
        .into_any_element();
        let live = widgets::select(
            "side-chats-live",
            "Side chats running at once",
            &theme,
            |card: &mut Self| &mut card.live_select,
        )
        .options(
            LIVE_CHOICES
                .into_iter()
                .map(|live| widgets::SelectOption::new(live.to_string())),
            nearest(&LIVE_CHOICES, limits.max_live_children),
        )
        .width(112.0)
        .on_select(|card, ix, _, cx| card.set_live(LIVE_CHOICES[ix], cx))
        .render(&self.live_select, cx)
        .into_any_element();
        let unheld = widgets::select(
            "side-chats-unheld-access",
            "When an agent can’t hold Read only",
            &theme,
            |card: &mut Self| &mut card.unheld_select,
        )
        .options(
            UnheldAccess::ALL
                .into_iter()
                .map(|choice| widgets::SelectOption::new(choice.label())),
            UnheldAccess::ALL
                .iter()
                .position(|choice| *choice == settings.unheld_access)
                .unwrap_or(0),
        )
        .width(148.0)
        .on_select(|card, ix, _, cx| card.set_unheld(UnheldAccess::ALL[ix], cx))
        .render(&self.unheld_select, cx)
        .into_any_element();
        let accent = theme.accent;
        let switch = div()
            .id("side-chats-report-back")
            .flex_none()
            .w(px(widgets::SWITCH_WIDTH))
            .h(px(40.0))
            .flex()
            .items_center()
            .justify_center()
            .role(gpui::Role::Switch)
            .aria_label("Let side chats report back to their parent")
            .aria_toggled(if on {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .tab_index(0)
            .focus_visible(move |style| style.border_2().border_color(accent))
            .cursor_pointer()
            .child(widgets::toggle_switch(&theme, on, "side-chats-report-back"))
            .on_click(cx.listener(|card, _, _, cx| card.toggle(cx)))
            .on_key_down(cx.listener(|card, event: &gpui::KeyDownEvent, _, cx| {
                if !event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    cx.stop_propagation();
                    card.toggle(cx);
                }
            }));
        widgets::section(
            &theme,
            "Side chats",
            widgets::section_card(&theme)
                .mt_0()
                .child(
                    widgets::card_row(&theme, true)
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(160.0))
                                .child(widgets::row_title(
                                    &theme,
                                    "Let side chats report back to their parent",
                                ))
                                .child(widgets::meta_line(
                                    &theme,
                                    vec![
                                        div()
                                            .child(
                                                "When a side chat an agent started finishes, asks \
                                             something or fails, its parent agent hears about \
                                             it and picks up. Questions and failures \
                                             notify you either way.",
                                            )
                                            .into_any_element(),
                                    ],
                                )),
                        )
                        .child(switch),
                )
                .child(Self::row(
                    &theme,
                    "How deep side chats go",
                    "At 1 level, only your sessions start side chats. Deeper, a side \
                 chat can start its own, and hears back from them itself.",
                    depth,
                ))
                .child(Self::row(
                    &theme,
                    "Side chats running at once",
                    "Per session, counting side chats of side chats. Past it, an agent \
                 is told which ones are running, so it can wait for them.",
                    live,
                ))
                .child(Self::row(
                    &theme,
                    "When an agent can’t hold Read only",
                    "Only Claude Code and Codex hold Read only or Can edit, and not on \
                 Windows. Ask me stops the session with a button to run it with Full \
                 access. Use Full access also covers scheduled automations you wrote; \
                 those that outside text can start still ask.",
                    unheld,
                )),
        )
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_engine_reads_the_limits_the_app_writes() {
        let mut settings = crate::settings::UiSettings::default();
        assert_eq!(settings.orchestration.max_depth, 1);
        assert_eq!(settings.orchestration.max_live_children, 8);
        settings.orchestration.max_depth = 2;
        settings.orchestration.max_live_children = 16;
        let value = serde_json::to_value(&settings).unwrap();
        let read = halterio_proto::orchestration::OrchestrationSettings::from_ui_settings(&value);
        assert_eq!((read.max_depth, read.max_live_children), (2, 16));
        assert!(super::DEPTH_CHOICES.contains(&halterio_proto::orchestration::DEFAULT_MAX_DEPTH));
        assert!(
            super::LIVE_CHOICES.contains(&halterio_proto::orchestration::DEFAULT_MAX_LIVE_CHILDREN)
        );
        assert_eq!(
            super::DEPTH_CHOICES.map(super::depth_label),
            ["1 level", "2 levels", "3 levels"]
        );
    }

    #[test]
    fn the_engine_reads_the_key_the_app_writes() {
        let mut settings = crate::settings::UiSettings::default();
        assert!(settings.side_chats_report_back, "on by default");
        settings.side_chats_report_back = false;
        let value = serde_json::to_value(&settings).unwrap();
        assert_eq!(
            value[halterio_engine::parent_wake::SETTING],
            serde_json::Value::Bool(false)
        );
    }
}
