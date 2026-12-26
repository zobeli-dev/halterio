//! Settings → Customizations (docs/customizations.md): what agents added to
//! this computer's window, how each is doing, and the person's controls:
//! review what one asks for (the approval window), turn it off or on,
//! remove it. An agent can't do any of these but turn one off.

use gpui::{
    AnyElement, Context, Entity, SharedString, Subscription, Task, Window, div, prelude::*, px,
};
use halterio_rpc::methods;
use serde_json::json;

use crate::customizations::{Host, Item};
use crate::popover;
use crate::settings::widgets;
use crate::state::AppState;
use crate::theme::Theme;

pub struct CustomizationsPage {
    state: Entity<AppState>,
    host: Option<Entity<Host>>,
    scroll: widgets::PageScroll,
    error: Option<SharedString>,
    busy: Option<String>,
    remove_confirm: Option<String>,
    task: Option<Task<()>>,
    _observe: Vec<Subscription>,
}

impl CustomizationsPage {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let host = crate::customizations::host(cx);
        let mut observe = vec![cx.observe(&state, |_, _, cx| cx.notify())];
        if let Some(host) = &host {
            observe.push(cx.observe(host, |_, _, cx| cx.notify()));
        }
        Self {
            state,
            host,
            scroll: widgets::PageScroll::default(),
            error: None,
            busy: None,
            remove_confirm: None,
            task: None,
            _observe: observe,
        }
    }

    fn call(&mut self, id: &str, method: &'static str, params: serde_json::Value, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            self.error = Some(crate::user_error::engine_unavailable(self.state.read(cx)).into());
            cx.notify();
            return;
        };
        self.busy = Some(id.to_owned());
        cx.notify();
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = engine.client().call(method, params).await;
            let _ = this.update(cx, |page, cx| {
                page.busy = None;
                if let Err(error) = result {
                    page.error = Some(crate::user_error::quiet("change the customization", &error).into());
                }
                cx.notify();
            });
        }));
    }

    fn set_off(&mut self, id: &str, off: bool, cx: &mut Context<Self>) {
        self.call(id, methods::SET_CUSTOMIZATION_OFF, json!({ "id": id, "off": off }), cx);
    }

    fn remove(&mut self, id: &str, cx: &mut Context<Self>) {
        self.remove_confirm = None;
        self.call(id, methods::REMOVE_CUSTOMIZATION, json!({ "id": id }), cx);
    }

    fn review(&mut self, item: &Item, cx: &mut Context<Self>) {
        crate::customizations::approval::open(self.state.clone(), item.clone(), cx);
    }

    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
    }

    fn render_item(&self, item: &Item, first: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let raw = &item.raw;
        let runtime = self
            .host
            .as_ref()
            .and_then(|h| h.read(cx).runtime(&item.id).cloned());
        let (pill, tone) = match item.status.as_str() {
            "on" => ("On", theme.success),
            "waiting" => ("Waiting for you", theme.warning),
            "declined" => ("Not allowed", theme.text_muted),
            "off" => ("Off", theme.text_muted),
            _ => ("Broken", theme.danger),
        };
        let description = raw["description"].as_str().unwrap_or_default().to_owned();
        let asks: Vec<String> = raw["asks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| a.as_str().map(str::to_owned))
            .collect();
        let commands: Vec<String> = raw["commands"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| a.as_str().map(str::to_owned))
            .collect();
        let hosts: Vec<String> = raw["hosts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| a.as_str().map(str::to_owned))
            .collect();
        let error = raw["error"].as_str().map(str::to_owned).or_else(|| {
            runtime
                .as_ref()
                .and_then(|r| r.error.clone())
                .filter(|_| item.status == "on")
        });
        let slow = runtime.as_ref().and_then(|r| r.slow.clone());
        let mut places: Vec<String> = runtime
            .as_ref()
            .map(|r| {
                r.placements
                    .iter()
                    .map(|p| match (&p.title, p.side) {
                        (Some(title), _) if p.slot == halterio_customize::Slot::Page => {
                            format!("Sidebar page “{title}”")
                        }
                        (Some(title), _) => format!("Panel “{title}”"),
                        (None, halterio_customize::window::Side::Replace) => {
                            format!("replaces {}", p.slot.selector())
                        }
                        (None, _) => p.slot.selector().to_owned(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        if let Some(hidden) = runtime.as_ref().map(|r| &r.hidden).filter(|h| !h.is_empty()) {
            let hidden: Vec<&str> = hidden.iter().map(|e| e.selector()).collect();
            places.push(format!("hides {}", hidden.join(", ")));
        }
        // An update broke it: an agent that fixes it is one click away.
        let fix = self
            .host
            .as_ref()
            .and_then(|h| h.read(cx).broke_on_update(&item.id).map(|broke| broke.prompt.clone()));
        let id = item.id.clone();
        let busy = self.busy.as_deref() == Some(id.as_str());
        let can_review = matches!(item.status.as_str(), "waiting" | "declined");
        let off = item.status == "off";
        let confirming = self.remove_confirm.as_deref() == Some(id.as_str());

        let mut meta = vec![div().child(SharedString::from(id.clone())).into_any_element()];
        if !places.is_empty() {
            meta.push(div().child(SharedString::from(places.join(", "))).into_any_element());
        }
        let line = |text: String, color: gpui::Hsla| {
            div()
                .mt(px(4.0))
                .text_size(crate::typography::ui_rems(12.0))
                .line_height(crate::typography::ui_rems(16.0))
                .text_color(color)
                .child(SharedString::from(text))
        };
        let mut actions = div().flex().flex_row().items_center().gap(px(4.0)).flex_none();
        if can_review {
            let review_item = item.clone();
            actions = actions.child(
                widgets::action_button(theme, widgets::ActionTone::Filled)
                    .id(SharedString::from(format!("customization-review-{id}")))
                    .child("Review…")
                    .on_click(cx.listener(move |page, _, _, cx| page.review(&review_item, cx))),
            );
        }
        if let Some(prompt) = fix {
            actions = actions.child(
                widgets::action_button(theme, widgets::ActionTone::Filled)
                    .id(SharedString::from(format!("customization-fix-{id}")))
                    .child("Fix with an agent")
                    .on_click(move |_, window, cx| {
                        crate::customizations::fix_with_an_agent(&prompt, window, cx)
                    }),
            );
        }
        if item.status != "broken" {
            let toggle_id = id.clone();
            actions = actions.child(
                widgets::action_button(theme, widgets::ActionTone::Quiet)
                    .id(SharedString::from(format!("customization-toggle-{id}")))
                    .child(if off { "Turn on" } else { "Turn off" })
                    .on_click(cx.listener(move |page, _, _, cx| {
                        if !busy {
                            page.set_off(&toggle_id, !off, cx)
                        }
                    })),
            );
        }
        let remove_id = id.clone();
        actions = actions.child(
            widgets::action_button(
                theme,
                if confirming {
                    widgets::ActionTone::Danger
                } else {
                    widgets::ActionTone::QuietDanger
                },
            )
            .id(SharedString::from(format!("customization-remove-{id}")))
            .child(if confirming { "Remove for good" } else { "Remove" })
            .on_click(cx.listener(move |page, _, _, cx| {
                if page.remove_confirm.as_deref() == Some(remove_id.as_str()) {
                    page.remove(&remove_id, cx);
                } else {
                    page.remove_confirm = Some(remove_id.clone());
                    cx.notify();
                }
            })),
        );

        widgets::card_row(theme, first)
            .items_start()
            .child(
                div()
                    .flex_1()
                    .min_w(px(220.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(widgets::row_title(theme, item.name.clone()))
                            .child(
                                div()
                                    .px(px(6.0))
                                    .rounded(px(5.0))
                                    .bg(tone.opacity(0.12))
                                    .text_size(crate::typography::ui_rems(11.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(tone)
                                    .child(pill),
                            ),
                    )
                    .when(!description.is_empty(), |el| {
                        el.child(line(description.clone(), theme.text_muted))
                    })
                    .child(div().mt(px(2.0)).child(widgets::meta_line(theme, meta)))
                    .when(!asks.is_empty(), |el| {
                        let mut asked = asks.join(" · ");
                        if !commands.is_empty() {
                            asked.push_str(&format!(" ({})", commands.join(", ")));
                        }
                        if !hosts.is_empty() {
                            asked.push_str(&format!(" · only {}", hosts.join(", ")));
                        }
                        el.child(line(asked, theme.text_muted))
                    })
                    .when_some(error, |el, error| el.child(line(error, theme.danger)))
                    .when_some(slow, |el, slow| el.child(line(format!("Slow: {slow}"), theme.warning))),
            )
            .child(actions)
            .into_any_element()
    }
}

impl popover::ScrollRailHost for CustomizationsPage {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.scroll.rail_scroll()
    }
}

/// What the page lists: the host's items.
fn items(page: &CustomizationsPage, cx: &gpui::App) -> Vec<Item> {
    page.host
        .as_ref()
        .map(|h| h.read(cx).items().to_vec())
        .unwrap_or_default()
}

impl Render for CustomizationsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::toast::take_error(&mut self.error, cx);
        let theme = Theme::of(cx).for_settings_surface();
        let items = items(self, cx);
        let count = items.len();
        let body: AnyElement = if items.is_empty() {
            widgets::section_card(&theme)
                .child(
                    div()
                        .p(px(16.0))
                        .text_size(crate::typography::ui_rems(12.5))
                        .line_height(crate::typography::ui_rems(18.0))
                        .text_color(theme.text_muted)
                        .child(
                            "None yet. Ask an agent, for example: “Add a chip above the message \
                             box that shows the branch and how many files changed.”",
                        ),
                )
                .into_any_element()
        } else {
            let mut card = widgets::section_card(&theme);
            for (ix, item) in items.iter().enumerate() {
                card = card.child(self.render_item(item, ix == 0, &theme, cx));
            }
            card.into_any_element()
        };
        let scrollbar = widgets::rail(&mut self.scroll, "customizations-rail", &theme, cx, |page: &mut Self| {
            &mut page.scroll
        });
        div()
            .id("customizations-scroll-host")
            .relative()
            .size_full()
            .on_hover(cx.listener(Self::on_scroll_hovered))
            .child(
                crate::edge_fade::edge_faded(
                    16.0,
                    true,
                    true,
                    div()
                        .id("customizations-page")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll.scroll)
                        .child(
                            widgets::page_column()
                                .child(widgets::page_header(
                                    &theme,
                                    "Customizations",
                                    (count > 0).then_some(count),
                                ))
                                .child(widgets::page_subtitle(
                                    &theme,
                                    if crate::customizations::paused() {
                                        "Customizations are paused: Halterio was started with \
                                         HALTERIO_CUSTOMIZATIONS=off. Start it without that to run them."
                                    } else {
                                        "What agents added to this computer’s window. Each runs in a sandbox; \
                                         running programs, reaching the network or running in the background \
                                         waits for you to allow it. They keep working as Halterio updates; one \
                                         that an update breaks is turned off and can be fixed by an agent."
                                    },
                                ))
                                .child(body),
                        ),
                )
                .fade_overflow_y(&self.scroll.scroll),
            )
            .children(scrollbar)
    }
}
