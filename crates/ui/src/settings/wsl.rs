//! Settings → Devices → WSL (docs/design/wsl.md, W3): one row per WSL distro
//! with a switch. Turning one on makes the engine install, start and pair
//! Halterio's Linux engine inside it, after which the distro is a device of
//! its own ("Ubuntu (WSL)") in the sidebar and pickers.
//!
//! Hidden unless the engine reports WSL (Windows with `wsl.exe`); an engine
//! from before WSL support never answers, and the section stays hidden too.

use std::collections::HashSet;

use gpui::{AnyElement, Context, Entity, SharedString, Task, Window, div, prelude::*, px};
use serde::Deserialize;

use halterio_rpc::methods;

use crate::settings::widgets;
use crate::state::AppState;
use crate::theme::Theme;

/// What `ListWslDistros` / `WatchWslDistros` answer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WslOverview {
    #[serde(default)]
    pub available: bool,
    #[serde(default)]
    pub distros: Vec<WslDistro>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WslDistro {
    pub name: String,
    #[serde(default)]
    pub is_default: bool,
    /// `running`, `stopped`, … or WSL's own (localized) wording.
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub version: u8,
    #[serde(default)]
    pub enabled: bool,
    /// `off`, `installing`, `starting`, `pairing`, `connected` or `error`.
    #[serde(default)]
    pub status: String,
    /// The distro's device id once it's paired.
    #[serde(default)]
    pub host_id: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

/// The distro's state as WSL reports it, for the meta line. Pure.
pub fn state_label(state: &str) -> String {
    match state {
        "running" => "Running".into(),
        "stopped" => "Stopped".into(),
        "installing" => "Installing".into(),
        "converting" => "Converting".into(),
        "uninstalling" => "Uninstalling".into(),
        other => other.into(),
    }
}

/// What Halterio is doing with the distro, or `None` while it's off. Pure.
pub fn status_label(distro: &WslDistro) -> Option<&'static str> {
    if !distro.enabled {
        return None;
    }
    Some(match distro.status.as_str() {
        "installing" => "Installing Halterio\u{2026}",
        "starting" => "Starting\u{2026}",
        "pairing" => "Connecting\u{2026}",
        "connected" => "Connected",
        "error" => "Not connected",
        _ => "Starting\u{2026}",
    })
}

pub struct WslSection {
    state: Entity<AppState>,
    overview: Option<WslOverview>,
    /// Distros whose switch was flipped and the engine hasn't confirmed.
    pending: HashSet<String>,
    error: Option<SharedString>,
    _watch: Option<Task<()>>,
    task: Option<Task<()>>,
}

impl WslSection {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let watch = state.read(cx).engine().cloned().map(|engine| {
            cx.spawn(async move |this, cx| {
                let Ok(mut rx) = engine
                    .client()
                    .subscribe_scoped(methods::WATCH_WSL_DISTROS, serde_json::json!({}))
                    .await
                else {
                    return;
                };
                while let Some(value) = rx.recv().await {
                    let Ok(overview) = serde_json::from_value::<WslOverview>(value) else {
                        continue;
                    };
                    if this
                        .update(cx, |section, cx| section.apply(overview, cx))
                        .is_err()
                    {
                        return;
                    }
                }
            })
        });
        Self {
            state,
            overview: None,
            pending: HashSet::new(),
            error: None,
            _watch: watch,
            task: None,
        }
    }

    /// Fixtures and tests: the distros as the engine would report them.
    pub fn fixture_overview(&mut self, overview: WslOverview, cx: &mut Context<Self>) {
        self.apply(overview, cx);
    }

    fn apply(&mut self, overview: WslOverview, cx: &mut Context<Self>) {
        self.pending
            .retain(|name| !overview.distros.iter().any(|distro| &distro.name == name));
        self.overview = Some(overview);
        cx.notify();
    }

    pub(crate) fn toggle(&mut self, name: String, cx: &mut Context<Self>) {
        if self.pending.contains(&name) {
            return;
        }
        let Some(distro) = self
            .overview
            .as_mut()
            .and_then(|overview| overview.distros.iter_mut().find(|d| d.name == name))
        else {
            return;
        };
        let enabled = !distro.enabled;
        // Shown at once; the engine's watch confirms it.
        distro.enabled = enabled;
        distro.status = if enabled { "starting" } else { "off" }.into();
        distro.error = None;
        self.pending.insert(name.clone());
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            cx.notify();
            return;
        };
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(
                    methods::SET_WSL_DISTRO_ENABLED,
                    serde_json::json!({ "name": name, "enabled": enabled }),
                )
                .await;
            this.update(cx, |section, cx| {
                match result {
                    Ok(value) => {
                        if let Ok(overview) = serde_json::from_value::<WslOverview>(value) {
                            section.apply(overview, cx);
                        }
                    }
                    Err(err) => {
                        section.pending.remove(&name);
                        if let Some(distro) = section
                            .overview
                            .as_mut()
                            .and_then(|o| o.distros.iter_mut().find(|d| d.name == name))
                        {
                            distro.enabled = !enabled;
                            distro.status = if enabled { "off" } else { "connected" }.into();
                        }
                        section.error = Some(
                            crate::user_error::describe(
                                &format!("turn {name} {}", on_off(enabled)),
                                err,
                            )
                            .into(),
                        );
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn render_row(
        &self,
        theme: &Theme,
        ix: usize,
        distro: &WslDistro,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let accent = theme.accent;
        let mut meta: Vec<AnyElement> = Vec::new();
        if distro.version > 0 {
            meta.push(
                div()
                    .child(SharedString::from(format!("WSL {}", distro.version)))
                    .into_any_element(),
            );
        }
        if !distro.state.is_empty() {
            meta.push(
                div()
                    .child(SharedString::from(state_label(&distro.state)))
                    .into_any_element(),
            );
        }
        if let Some(status) = status_label(distro) {
            let connected = distro.status == "connected";
            meta.push(
                div()
                    .when(connected, |el| el.text_color(theme.success_muted))
                    .when(distro.status == "error", |el| {
                        el.text_color(theme.warning_muted)
                    })
                    .child(SharedString::from(status))
                    .into_any_element(),
            );
        }
        let title = if distro.is_default {
            format!("{} (default)", distro.name)
        } else {
            distro.name.clone()
        };
        let label = format!("Use {} with Halterio", distro.name);
        let on = distro.enabled;
        // Until the engine confirms a flip, a second one would race it.
        let waiting = self.pending.contains(&distro.name);
        let name = distro.name.clone();
        let key_name = distro.name.clone();
        widgets::card_row(theme, ix == 0)
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.0))
                    .child(widgets::row_title(theme, title))
                    .child(widgets::meta_line(theme, meta))
                    .when_some(
                        distro.error.clone().filter(|_| distro.enabled),
                        |el, error| {
                            el.child(
                                div()
                                    .mt(px(4.0))
                                    .text_size(crate::typography::ui_rems(
                                        widgets::ROW_DESCRIPTION_SIZE,
                                    ))
                                    .line_height(crate::typography::ui_rems(16.0))
                                    .text_color(theme.warning_muted)
                                    .child(SharedString::from(sentence(&error))),
                            )
                        },
                    ),
            )
            .child(
                div()
                    .id(("wsl-distro", ix))
                    .flex_none()
                    .w(px(widgets::SWITCH_WIDTH))
                    .h(px(40.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .role(gpui::Role::Switch)
                    .aria_label(label)
                    .aria_toggled(if on {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .tab_index(0)
                    .focus_visible(move |style| style.border_2().border_color(accent))
                    .when(waiting, |el| el.opacity(0.6))
                    .when(!waiting, |el| {
                        el.cursor_pointer()
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.toggle(name.clone(), cx)),
                            )
                            .on_key_down(cx.listener(
                                move |this, event: &gpui::KeyDownEvent, _, cx| {
                                    if !event.is_held
                                        && matches!(event.keystroke.key.as_str(), "enter" | "space")
                                    {
                                        cx.stop_propagation();
                                        this.toggle(key_name.clone(), cx);
                                    }
                                },
                            ))
                    })
                    .child(widgets::toggle_switch(theme, on, format!("wsl-{ix}"))),
            )
            .into_any_element()
    }
}

/// The engine's messages start lowercase, to read inside a longer one.
fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn on_off(enabled: bool) -> &'static str {
    if enabled { "on" } else { "off" }
}

fn note(theme: &Theme, text: &'static str) -> gpui::Div {
    div()
        .px(px(8.0))
        .mt(px(8.0))
        .text_size(crate::typography::ui_rems(widgets::ROW_DESCRIPTION_SIZE))
        .line_height(crate::typography::ui_rems(16.0))
        .text_color(theme.text_muted)
        .child(SharedString::from(text))
}

impl Render for WslSection {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::toast::take_error(&mut self.error, cx);
        let theme = Theme::of(cx).for_settings_surface();
        let Some(overview) = self.overview.clone().filter(|o| o.available) else {
            return div().id("wsl-section");
        };
        let mut card = widgets::section_card(&theme).mt(px(8.0));
        if let Some(error) = &overview.error {
            card = card.child(
                widgets::card_row(&theme, true).child(
                    div()
                        .text_size(crate::typography::ui_rems(13.0))
                        .text_color(theme.warning_muted)
                        .child(SharedString::from(crate::user_error::quiet(
                            "list the WSL distros",
                            error,
                        ))),
                ),
            );
        } else if overview.distros.is_empty() {
            card = card.child(
                widgets::card_row(&theme, true).child(
                    div()
                        .text_size(crate::typography::ui_rems(13.0))
                        .text_color(theme.text_muted)
                        .child(SharedString::from(
                            "No Linux distributions are installed. Run wsl --install in \
                             PowerShell to add one.",
                        )),
                ),
            );
        } else {
            for (ix, distro) in overview.distros.iter().enumerate() {
                card = card.child(self.render_row(&theme, ix, distro, cx));
            }
        }
        div()
            .id("wsl-section")
            .flex()
            .flex_col()
            .child(widgets::section_label(&theme, "WSL").mt(px(32.0)))
            .child(card)
            .child(note(
                &theme,
                "Halterio runs its engine inside each distro you turn on, so the distro’s \
                 agents, projects and terminals show up as a device of their own.",
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn distro(enabled: bool, status: &str) -> WslDistro {
        WslDistro {
            name: "Ubuntu".into(),
            is_default: true,
            state: "running".into(),
            version: 2,
            enabled,
            status: status.into(),
            host_id: None,
            error: None,
        }
    }

    #[test]
    fn the_engine_view_deserializes() {
        let overview: WslOverview = serde_json::from_value(serde_json::json!({
            "available": true,
            "distros": [{
                "name": "Ubuntu",
                "isDefault": true,
                "state": "running",
                "version": 2,
                "hidden": false,
                "enabled": true,
                "status": "connected",
                "hostId": "dev-1",
            }],
        }))
        .unwrap();
        assert!(overview.available);
        let mut expected = distro(true, "connected");
        expected.host_id = Some("dev-1".into());
        assert_eq!(overview.distros[0], expected);
    }

    #[test]
    fn labels_say_what_halterio_does_only_while_on() {
        assert_eq!(status_label(&distro(false, "off")), None);
        assert_eq!(status_label(&distro(true, "connected")), Some("Connected"));
        assert_eq!(
            status_label(&distro(true, "installing")),
            Some("Installing Halterio\u{2026}")
        );
        assert_eq!(status_label(&distro(true, "error")), Some("Not connected"));
        assert_eq!(state_label("running"), "Running");
        assert_eq!(sentence("the engine stopped"), "The engine stopped");
        assert_eq!(sentence(""), "");
        assert_eq!(state_label("Wird ausgeführt"), "Wird ausgeführt");
    }

    #[gpui::test]
    fn the_switch_flips_at_once_and_the_engine_view_wins(cx: &mut gpui::TestAppContext) {
        let state = cx.new(|_| AppState::new());
        let section = cx.new(|cx| WslSection::new(state, cx));
        section.update(cx, |section, cx| {
            section.fixture_overview(
                WslOverview {
                    available: true,
                    distros: vec![distro(false, "off")],
                    error: None,
                },
                cx,
            );
            section.toggle("Ubuntu".into(), cx);
            let shown = &section.overview.as_ref().unwrap().distros[0];
            assert!(shown.enabled);
            assert_eq!(shown.status, "starting");
            assert!(section.pending.contains("Ubuntu"));

            section.fixture_overview(
                WslOverview {
                    available: true,
                    distros: vec![distro(true, "pairing")],
                    error: None,
                },
                cx,
            );
            assert!(section.pending.is_empty());
            assert_eq!(
                section.overview.as_ref().unwrap().distros[0].status,
                "pairing"
            );
        });
    }
}
