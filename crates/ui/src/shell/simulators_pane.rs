//! The Simulators surface in a session's side pane: this computer's iOS
//! Simulators and Android Emulators (`crate::simulators`). Opened from the
//! surface picker, or by itself when the chat's agent opens a simulator.

use super::*;
use crate::simulators::{SimulatorsPanel, SimulatorsPanelEvent};

pub(super) struct SimulatorsPane {
    panel: Option<Entity<SimulatorsPanel>>,
    _sub: Option<Subscription>,
}

impl SimulatorsPane {
    pub(super) fn new(state: Entity<AppState>, cx: &mut Context<Shell>) -> Self {
        if !crate::simulators::offered() {
            return Self {
                panel: None,
                _sub: None,
            };
        }
        let panel = cx.new(|cx| SimulatorsPanel::new(state, cx));
        let sub = cx.subscribe(&panel, |shell: &mut Shell, _, event, cx| match event {
            SimulatorsPanelEvent::AgentOpened { caller } => {
                let ours = caller
                    .as_deref()
                    .is_none_or(|chat| chat == shell.active_chat.as_str());
                if ours {
                    shell.open_simulators_surface(cx);
                }
            }
        });
        Self {
            panel: Some(panel),
            _sub: Some(sub),
        }
    }
}

impl Shell {
    pub(super) fn simulators_offered(&self) -> bool {
        self.simulators.panel.is_some()
    }

    pub(super) fn simulators_tab_title(&self, cx: &App) -> SharedString {
        self.simulators
            .panel
            .as_ref()
            .map(|panel| panel.read(cx).tab_title())
            .unwrap_or_else(|| "Simulators".into())
    }

    pub(super) fn simulators_busy(&self, cx: &App) -> bool {
        self.simulators
            .panel
            .as_ref()
            .is_some_and(|panel| panel.read(cx).busy())
    }

    /// Show the Simulators surface in this chat's pane.
    pub(super) fn open_simulators_surface(&mut self, cx: &mut Context<Self>) {
        if !self.simulators_offered() {
            return;
        }
        let key = self.panel_key(cx);
        let tabs = self.right_tabs.entry(key).or_default();
        if !tabs.contains(&RightSurface::Simulators) {
            tabs.push(RightSurface::Simulators);
        }
        self.set_right_active(RightSurface::Simulators, cx);
        self.set_surfaces_open(true, cx);
    }

    /// Tell the panel whether its surface is on screen: its native screen
    /// layer shows only then. Returns whether that layer may be showing.
    pub(super) fn sync_simulators_presentation(
        &mut self,
        active: bool,
        occlusion: Pixels,
        cx: &mut Context<Self>,
    ) -> bool {
        let shown = active && self.resolved_right_active(cx) == RightSurface::Simulators;
        let Some(panel) = &self.simulators.panel else {
            return false;
        };
        panel.update(cx, |panel, _| panel.set_presented(shown, occlusion));
        shown && panel.read(cx).shows_native_screen()
    }

    pub(super) fn render_simulators_surface(&mut self, cx: &mut Context<Self>) -> AnyElement {
        match &self.simulators.panel {
            Some(panel) => panel.clone().into_any_element(),
            None => self.render_surface_picker(cx),
        }
    }
}
