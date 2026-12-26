//! The model picker's three-column panel (the default presentation; the
//! effort-slider card in `compact.rs` is the opt-in alternative):
//!
//! - a rail on the left: the favorites star, then one brand mark per agent;
//!   the viewed one wears an accent bar on the rail's edge;
//! - the search field over the viewed tab's model list in the middle;
//! - the selected model's reasoning ladder on the right, every level in
//!   view with the default marked, then the model's other settings;
//! - Standard and Fast along the bottom when the model has a fast mode,
//!   and the model's on/off options (Ultracode, Thinking) as switches at
//!   the bottom's right end, always in view whatever the ladder's length.
//!
//! The panel keeps one height while it is open: switching models or agents
//! only moves rows inside it, never the card's edges.
use super::*;
use gpui::AnimationExt as _;

/// The whole card, borders included.
pub(super) const PANEL_WIDTH: f32 = 552.0;
/// The card's height at most; the space beside the trigger caps it.
pub(super) const PANEL_HEIGHT: f32 = 392.0;
const RAIL_WIDTH: f32 = 48.0;
const RAIL_TAB: f32 = 32.0;
const SIDE_WIDTH: f32 = 208.0;
const FOOTER_HEIGHT: f32 = 44.0;
/// The search row above the list (it draws its own bottom hairline).
const SEARCH_HEIGHT: f32 = 40.0;
const LEVEL_ROW_HEIGHT: f32 = 30.0;
/// The card's 1pt border, top and bottom.
const CARD_BORDERS: f32 = 2.0;

impl Pickers {
    /// The three-column panel is the model picker unless the compact card
    /// is chosen in Settings. The title picker keeps its narrow list.
    pub(super) fn wide_model_picker(&self, cx: &App) -> bool {
        #[cfg(test)]
        if self.force_list_layout {
            return false;
        }
        self.title.is_none() && !crate::settings::compact_model_picker(cx)
    }

    /// How many reasoning levels the right column lists.
    pub(super) fn panel_levels_len(&self, cx: &App) -> usize {
        self.compact_effort(cx)
            .map_or(0, |effort| effort.labels.len())
    }

    /// The right column's setting rows: the model's settings minus the
    /// effort ladder, fast mode and the switches, which have their own
    /// controls.
    pub(super) fn panel_setting_groups(&self, cx: &App) -> Vec<SettingGroup> {
        let hidden = self.compact_hidden_options(cx);
        self.setting_groups(cx)
            .into_iter()
            .filter(|group| {
                Self::compact_option_visible(&group.id, &hidden) && switch_state(group).is_none()
            })
            .collect()
    }

    /// The selected model's on/off options (Ultracode, Thinking): switches
    /// in the footer.
    pub(super) fn panel_switches(&self, cx: &App) -> Vec<SettingGroup> {
        let hidden = self.compact_hidden_options(cx);
        self.setting_groups(cx)
            .into_iter()
            .filter(|group| {
                Self::compact_option_visible(&group.id, &hidden) && switch_state(group).is_some()
            })
            .collect()
    }

    /// Enter on the panel's cursor past the model rows: `index` counts the
    /// reasoning levels, then the setting rows (which open their choices).
    pub(super) fn activate_panel_control(&mut self, index: usize, cx: &mut Context<Self>) {
        let levels = self.panel_levels_len(cx);
        if index < levels {
            if let Some(effort) = self.compact_effort(cx) {
                self.pick_compact_effort(effort, index, cx);
            }
        } else if let Some(group) = self
            .panel_setting_groups(cx)
            .into_iter()
            .nth(index - levels)
        {
            self.activate_setting_row(group, cx);
        }
        cx.notify();
    }

    /// The footer's height: only when the model has a fast mode or a
    /// switch.
    pub(super) fn panel_footer_height(&self, cx: &App) -> f32 {
        if self.compact_fast_choice(cx).is_some() || !self.panel_switches(cx).is_empty() {
            FOOTER_HEIGHT
        } else {
            0.0
        }
    }

    /// The model list's height in a card `height` px tall.
    pub(super) fn panel_list_height(&self, height: f32, cx: &App) -> f32 {
        (height - CARD_BORDERS - self.panel_footer_height(cx) - SEARCH_HEIGHT).max(0.0)
    }

    /// Show the starred models, anchored on the selected row when it is
    /// starred, else the top.
    pub(super) fn view_favorites(&mut self, cx: &mut Context<Self>) {
        self.setting_menu = None;
        self.model_rail = ModelRail::Favorites;
        self.active = self.selected_model_index(cx);
        self.model_scroll_base().set_offset(gpui::Point::default());
        self.model_scroll
            .scroll_to_item(self.active, gpui::ScrollStrategy::Nearest);
        cx.notify();
    }

    /// The left rail: favorites, a hairline, then the agents on offer.
    pub(super) fn render_panel_rail(
        &mut self,
        descriptors: &[HarnessDescriptor],
        effective: Option<HarnessId>,
        favorites_view: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let theme = Theme::of(cx).for_popup();
        let tab =
            |id: gpui::ElementId,
             label: SharedString,
             icon: &'static str,
             size: f32,
             tint: Option<gpui::Hsla>,
             viewed: bool| {
                div()
                    .id(id)
                    .relative()
                    .flex_none()
                    .size(px(RAIL_TAB))
                    .rounded(px(popover::MENU_ITEM_RADIUS))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .role(gpui::Role::Tab)
                    .aria_label(label.clone())
                    .aria_selected(viewed)
                    .tooltip(crate::settings::widgets::text_tooltip(label))
                    .when(viewed, |el| el.bg(crate::theme::ink(0.06)))
                    .when(!viewed, |el| {
                        el.opacity(0.75)
                            .hover(|s| s.bg(crate::theme::ink(0.05)).opacity(1.0))
                    })
                    .child(crate::icons::icon(icon).size(px(size)).text_color(
                        tint.unwrap_or(if viewed { theme.text } else { theme.text_muted }),
                    ))
                    .when(viewed, |el| el.child(rail_indicator(theme.accent)))
            };
        let favorites = tab(
            "model-tab-favorites".into(),
            "Favorites".into(),
            crate::icons::STAR_BOLD,
            15.0,
            None,
            favorites_view,
        )
        .on_click(cx.listener(|this, _, _, cx| this.view_favorites(cx)));
        let agents = descriptors.iter().enumerate().map(|(ix, descriptor)| {
            let harness = descriptor.id;
            let (icon, tint) = harness_brand_icon(harness);
            tab(
                ("harness-tab", ix).into(),
                descriptor.name.clone().into(),
                icon,
                16.0,
                tint,
                !favorites_view && effective == Some(harness),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.setting_menu = None;
                this.model_rail = ModelRail::Harness;
                this.pick_harness(harness, cx);
                cx.notify();
            }))
        });
        div()
            .flex_none()
            .w(px(RAIL_WIDTH))
            .h_full()
            .border_r_1()
            .border_color(crate::theme::hairline(0.08))
            .child(
                div()
                    .id("model-panel-rail")
                    .size_full()
                    .overflow_y_scroll()
                    .py(px(popover::CARD_INSET + 4.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(2.0))
                    .role(gpui::Role::TabList)
                    .aria_label("Agents")
                    .child(favorites)
                    .child(
                        div()
                            .flex_none()
                            .w(px(20.0))
                            .h(px(1.0))
                            .my(px(4.0))
                            .bg(crate::theme::hairline(0.1)),
                    )
                    .children(agents),
            )
    }

    /// The right column: the selected model's reasoning levels, then its
    /// other settings as rows with their own choice menus.
    pub(super) fn render_panel_side(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::of(cx).for_popup();
        let effort = self.compact_effort(cx);
        let options = self.panel_setting_groups(cx).len();
        let first_level = self.model_rows_len(cx);
        let cursor = self.active;
        let model: Option<SharedString> = match self.model_name(cx) {
            ModelName::Named(label) => Some(label),
            _ => None,
        };
        let title = if effort.is_some() {
            "Reasoning"
        } else {
            "Settings"
        };
        let header = div()
            .flex_none()
            .h(px(SEARCH_HEIGHT))
            .px(px(12.0))
            .border_b_1()
            .border_color(crate::theme::hairline(0.08))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .flex_none()
                    .text_size(crate::typography::ui_rems(12.5))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text_muted)
                    .child(SharedString::from(title)),
            )
            .child(div().flex_1())
            .children(model.map(|model| {
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::typography::ui_rems(11.5))
                    .text_color(theme.text_faint)
                    .child(model)
            }));
        let levels = effort.map(|effort| {
            let default = effort.default_index();
            let selected = effort.selected;
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .id("panel-effort-levels")
                .role(gpui::Role::ListBox)
                .aria_label("Reasoning effort")
                .children(effort.labels.into_iter().enumerate().map(|(ix, label)| {
                    let is_selected = ix == selected;
                    let highlighted = cursor == first_level + ix;
                    div()
                        .id(("panel-effort", ix))
                        .debug_selector(move || format!("panel-effort-{ix}"))
                        .role(gpui::Role::ListBoxOption)
                        .aria_label(label.clone())
                        .aria_selected(is_selected)
                        .flex_none()
                        .h(px(LEVEL_ROW_HEIGHT))
                        .px(px(8.0))
                        .rounded(px(popover::MENU_ITEM_RADIUS))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .cursor_pointer()
                        .text_size(crate::typography::ui_rems(12.5))
                        .text_color(if is_selected {
                            theme.text
                        } else {
                            theme.text.opacity(0.85)
                        })
                        .when(is_selected, |el| el.font_weight(gpui::FontWeight::MEDIUM))
                        .when(highlighted, |el| el.bg(crate::theme::ink(0.05)))
                        .hover(|s| s.bg(crate::theme::ink(0.05)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(effort) = this.compact_effort(cx) {
                                this.pick_compact_effort(effort, ix, cx);
                                cx.notify();
                            }
                        }))
                        .child(div().flex_1().min_w_0().truncate().child(label))
                        .when(default == Some(ix), |el| el.child(default_badge(&theme)))
                        .child(div().flex_none().size(px(14.0)).when(is_selected, |el| {
                            el.child(
                                crate::icons::icon(crate::icons::CHECK)
                                    .size(px(14.0))
                                    .text_color(theme.text),
                            )
                        }))
                }))
        });
        let empty = (levels.is_none() && options == 0).then(|| {
            div()
                .px(px(8.0))
                .py(px(8.0))
                .text_size(crate::typography::ui_rems(12.0))
                .text_color(theme.text_muted)
                .child(SharedString::from("This model has no settings."))
        });
        let settings = (options > 0).then(|| {
            div()
                .when(levels.is_some(), |el| {
                    el.mt(px(popover::CARD_INSET))
                        .border_t_1()
                        .border_color(crate::theme::hairline(0.08))
                })
                .child(self.render_traits_sections(cx))
        });
        div()
            .flex_none()
            .w(px(SIDE_WIDTH))
            .h_full()
            .border_l_1()
            .border_color(crate::theme::hairline(0.08))
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .id("model-panel-side")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(popover::CARD_INSET))
                    .pt(px(popover::CARD_INSET))
                    .children(levels)
                    .children(settings)
                    .children(empty),
            )
            .into_any_element()
    }

    /// Standard and Fast as one segmented control along the bottom, when
    /// the selected model has a fast mode, and its switches at the right.
    pub(super) fn render_panel_footer(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let speed = self.compact_fast_choice(cx);
        let switches = self.panel_switches(cx);
        if speed.is_none() && switches.is_empty() {
            return None;
        }
        let theme = Theme::of(cx).for_popup();
        let speed = speed.map(|choice| self.render_panel_speed(choice, cx));
        let reduced = crate::motion::reduced_motion(cx);
        let switches = switches.into_iter().enumerate().map(|(ix, group)| {
            let on = switch_state(&group).unwrap_or(false);
            let label = SharedString::from(group.label.clone());
            div()
                .id(("panel-switch", ix))
                .debug_selector(move || format!("panel-switch-{ix}"))
                .role(gpui::Role::Switch)
                .aria_label(label.clone())
                .aria_toggled(if on {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .flex_none()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.flip_option(group.clone(), cx);
                    cx.notify();
                }))
                .child(tag_switch(&theme, &label, on, ix, reduced))
        });
        Some(
            div()
                .flex_none()
                .h(px(FOOTER_HEIGHT))
                .px(px(8.0))
                .border_t_1()
                .border_color(crate::theme::hairline(0.08))
                .flex()
                .items_center()
                .gap(px(4.0))
                .children(speed)
                .child(div().flex_1())
                .children(switches)
                .into_any_element(),
        )
    }

    /// The Standard/Fast segmented control.
    fn render_panel_speed(
        &mut self,
        (option, next, next_default, fast): (String, String, bool, bool),
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = Theme::of(cx).for_popup();
        let segment =
            |id: &'static str, label: &'static str, icon: Option<&'static str>, selected: bool| {
                let option = option.clone();
                let next = next.clone();
                div()
                    .id(id)
                    .debug_selector(move || id.to_owned())
                    .role(gpui::Role::RadioButton)
                    .aria_label(label)
                    .aria_toggled(if selected {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .h_full()
                    .px(px(10.0))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .text_size(crate::typography::ui_rems(12.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .when(selected, |el| {
                        el.bg(crate::theme::ink(0.09)).text_color(theme.text)
                    })
                    .when(!selected, |el| {
                        el.cursor_pointer()
                            .text_color(theme.text_muted)
                            .hover(|s| s.text_color(theme.text))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.pick_option(option.clone(), next.clone(), next_default, cx);
                                cx.notify();
                            }))
                    })
                    .children(icon.map(|icon| {
                        crate::icons::icon(if selected {
                            crate::icons::FAST_TIER_BOLD
                        } else {
                            icon
                        })
                        .size(px(12.0))
                        .text_color(if selected {
                            theme.accent
                        } else {
                            theme.text_muted
                        })
                    }))
                    .child(SharedString::from(label))
            };
        let control = div()
            .h(px(28.0))
            .p(px(2.0))
            .rounded(px(8.0))
            .bg(crate::theme::ink(0.04))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .id("panel-speed")
            .role(gpui::Role::RadioGroup)
            .aria_label("Speed")
            .child(segment("panel-speed-standard", "Standard", None, !fast))
            .child(segment(
                "panel-speed-fast",
                "Fast",
                Some(crate::icons::FAST_TIER),
                fast,
            ));
        control
    }
}

/// The viewed rail tab's 2px accent bar, laid on the rail's edge.
fn rail_indicator(tint: gpui::Hsla) -> gpui::Div {
    div()
        .absolute()
        .right(px(-(RAIL_WIDTH - RAIL_TAB) / 2.0))
        .top(px(7.0))
        .bottom(px(7.0))
        .w(px(2.0))
        .rounded(px(1.0))
        .bg(tint)
}

/// A footer switch drawn as its own JSX tag: off, the option's name in
/// mono with a dashed underline (it reads as "click me"); on, the brackets
/// spring in so it reads `<ultracode/>` on an amber wash. The label is the
/// state, with no track or knob.
fn tag_switch(theme: &Theme, label: &str, on: bool, ix: usize, reduced: bool) -> AnyElement {
    let name = SharedString::from(label.to_lowercase().replace(' ', ""));
    let base = div()
        .h(px(28.0))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .font_family(theme.font_mono.clone())
        .text_size(crate::typography::ui_rems(12.5))
        .font_weight(gpui::FontWeight::SEMIBOLD);
    if !on {
        let dash = crate::theme::ink(0.32);
        return base
            .id(("panel-tag-off", ix))
            .px(px(6.0))
            .text_color(theme.text_muted)
            .hover(|s| s.text_color(theme.text))
            .child(
                // The dashes sit under the word without widening it.
                div().relative().pb(px(2.0)).child(name).child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(px(1.0))
                        .overflow_hidden()
                        .flex()
                        .gap(px(2.0))
                        .children((0..40).map(|_| div().flex_none().w(px(3.0)).h_full().bg(dash))),
                ),
            )
            .into_any_element();
    }
    let bracket = |text: &'static str, from: f32| -> AnyElement {
        let el = div().relative().text_color(theme.accent).child(text);
        if reduced {
            return el.into_any_element();
        }
        el.with_animation(
            ("panel-tag-bracket", ix * 2 + usize::from(from > 0.0)),
            gpui::Animation::new(Duration::from_millis(420)),
            move |el, t| {
                // An underdamped spring: overshoots, then settles.
                let spring = 1.0 - (-7.0 * t).exp() * (12.0 * t).cos();
                el.left(px(from * (1.0 - spring)))
                    .opacity((t * 4.0).min(1.0))
            },
        )
        .into_any_element()
    };
    base.id(("panel-tag-on", ix))
        .px(px(8.0))
        .bg(theme.accent.opacity(0.16))
        .text_color(theme.text)
        .child(bracket("<", 6.0))
        .child(name)
        .child(bracket("/>", -6.0))
        .into_any_element()
}
