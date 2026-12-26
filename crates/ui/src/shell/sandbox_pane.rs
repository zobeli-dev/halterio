//! The Sandbox surface in a session's side pane
//! (`crate::cloud_sandbox::panel`). Offered in the surface picker and the
//! `+` menu only for a session whose agent has a sandbox; opened by the
//! sandbox line above the composer and by a transcript command card.
//!
//! One panel per session, made on first open, kept while the session has
//! the tab.

use std::collections::HashMap;

use super::*;
use crate::cloud_sandbox::panel::SandboxPanel;

#[derive(Default)]
pub(super) struct SandboxPane {
    panels: HashMap<String, Entity<SandboxPanel>>,
}

impl Shell {
    /// The session on screen has a sandbox record.
    pub(super) fn sandbox_offered(&self, cx: &App) -> bool {
        matches!(self.route, Route::Chat)
            && !self.active_chat.is_empty()
            && self
                .state
                .read(cx)
                .cloud_sandbox(&self.active_chat)
                .is_some()
    }

    /// The panel of the session on screen, made on first use.
    fn sandbox_panel(&mut self, cx: &mut Context<Self>) -> Option<Entity<SandboxPanel>> {
        if self.active_chat.is_empty() {
            return None;
        }
        let chat = self.active_chat.clone();
        if let Some(panel) = self.sandbox.panels.get(&chat) {
            return Some(panel.clone());
        }
        let state = self.state.clone();
        let panel = cx.new(|cx| SandboxPanel::new(state, chat.clone(), cx));
        // Repaint the tab's spinner as the panel changes.
        cx.observe(&panel, |_, _, cx| cx.notify()).detach();
        self.sandbox.panels.insert(chat, panel.clone());
        Some(panel)
    }

    /// Show the session's Sandbox surface, at `run` when a card named one.
    pub(super) fn open_sandbox_surface(&mut self, run: Option<String>, cx: &mut Context<Self>) {
        if !self.sandbox_offered(cx) {
            return;
        }
        let Some(panel) = self.sandbox_panel(cx) else {
            return;
        };
        // The first open shows the explanation; later ones don't. Saved
        // here, on the person's click, never while drawing.
        SandboxPanel::mark_explained(cx);
        panel.update(cx, |panel, cx| panel.focus_run(run, cx));
        let key = self.panel_key(cx);
        let tabs = self.right_tabs.entry(key).or_default();
        if !tabs.contains(&RightSurface::Sandbox) {
            tabs.push(RightSurface::Sandbox);
        }
        self.set_right_active(RightSurface::Sandbox, cx);
        self.set_surfaces_open(true, cx);
    }

    /// Show one of the session's sandboxes in its open surface (its name;
    /// `None`: the first).
    pub(super) fn select_sandbox(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        if let Some(panel) = self.sandbox.panels.get(&self.active_chat).cloned() {
            panel.update(cx, |panel, cx| panel.select(name, cx));
        }
    }

    /// The tab exists while the session's panel does.
    pub(super) fn sandbox_tab_shown(&self) -> bool {
        self.sandbox.panels.contains_key(&self.active_chat)
    }

    pub(super) fn sandbox_busy(&self, cx: &App) -> bool {
        self.sandbox
            .panels
            .get(&self.active_chat)
            .is_some_and(|panel| panel.read(cx).busy(cx))
    }

    /// A session closed its tab: its panel (and any output it follows) goes.
    pub(super) fn close_sandbox_surface(&mut self, panel_key: &str) {
        self.sandbox.panels.remove(panel_key);
    }

    pub(super) fn render_sandbox_surface(&mut self, cx: &mut Context<Self>) -> AnyElement {
        match self.sandbox.panels.get(&self.active_chat).cloned() {
            Some(panel) => panel.into_any_element(),
            None => self.render_surface_picker(cx),
        }
    }

    /// The Sandbox surface of the session on screen, for fixtures.
    #[cfg(any(test, feature = "sandbox-pane-fixture"))]
    pub fn fixture_sandbox_panel(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<Entity<SandboxPanel>> {
        self.open_sandbox_surface(None, cx);
        self.sandbox.panels.get(&self.active_chat).cloned()
    }
}
