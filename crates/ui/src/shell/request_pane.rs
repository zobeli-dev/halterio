//! The Request tab in a session's surface pane (IM46): `RightSurface::Request`
//! tabs over [`crate::http_request::RequestPanel`]. Each session keeps its
//! recent requests in memory here, shared by its Request tabs, and never
//! anywhere else: they can hold credentials.

use std::cell::RefCell;
use std::rc::Rc;

use super::*;
use crate::http_request::{RequestPanel, RequestPanelEvent, model::RequestHistory};

#[derive(Default)]
pub(super) struct RequestTabs {
    seq: u64,
    panels: std::collections::HashMap<u64, (Entity<RequestPanel>, Subscription)>,
    /// Per session (panel key). Dropped with the app.
    history: std::collections::HashMap<String, Rc<RefCell<RequestHistory>>>,
}

impl Shell {
    /// The picker's Request row: a new Request tab in this session's pane.
    pub(super) fn add_request_surface(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.panel_key(cx);
        let history = self
            .request_tabs
            .history
            .entry(key.clone())
            .or_default()
            .clone();
        self.request_tabs.seq += 1;
        let id = self.request_tabs.seq;
        let panel = cx.new(|cx| RequestPanel::new(history, window, cx));
        // The canvas has no session and so no servers yet.
        if !self.active_chat.is_empty()
            && let Some(handle) = self.state.read(cx).engine().cloned()
        {
            let chat_id = self.active_chat.clone();
            panel.update(cx, |panel, cx| panel.watch_previews(handle, chat_id, cx));
        }
        // The composer's own key, not the panel key: the new-session canvas
        // keeps its draft under "" (`AppState::composer_key`), while its
        // panel key is per space.
        let owner = self.state.read(cx).composer_key();
        let sub = cx.subscribe(&panel, move |this, _, event: &RequestPanelEvent, cx| {
            match event {
                RequestPanelEvent::Changed => cx.notify(),
                // Staged on the session the tab belongs to, even when another
                // one is on screen by now.
                RequestPanelEvent::AddToChat { label, text } => {
                    let card = crate::composer::request_card_link(label, text);
                    this.composer
                        .update(cx, |composer, cx| composer.add_card_for(&owner, &card, cx));
                }
            }
        });
        self.request_tabs.panels.insert(id, (panel.clone(), sub));
        self.right_tabs
            .entry(key)
            .or_default()
            .push(RightSurface::Request(id));
        self.set_right_active(RightSurface::Request(id), cx);
        self.set_surfaces_open(true, cx);
        let focus = panel.read(cx).address_focus(cx);
        window.focus(&focus, cx);
    }

    pub(super) fn request_tab_title(&self, id: u64, cx: &App) -> Option<SharedString> {
        let (panel, _) = self.request_tabs.panels.get(&id)?;
        Some(panel.read(cx).tab_title())
    }

    pub(super) fn request_busy(&self, id: u64, cx: &App) -> bool {
        self.request_tabs
            .panels
            .get(&id)
            .is_some_and(|(panel, _)| panel.read(cx).busy())
    }

    pub(super) fn render_request_surface(&mut self, id: u64, cx: &mut Context<Self>) -> AnyElement {
        match self.request_tabs.panels.get(&id) {
            Some((panel, _)) => panel.clone().into_any_element(),
            None => self.render_surface_picker(cx),
        }
    }

    /// Closing the tab drops its form and response; the session's history
    /// stays for its next Request tab.
    pub(super) fn close_request_surface(&mut self, id: u64) {
        self.request_tabs.panels.remove(&id);
    }

    /// Test hook: the session's recent requests.
    #[cfg(test)]
    pub(super) fn request_history_len(&self, key: &str) -> usize {
        self.request_tabs
            .history
            .get(key)
            .map_or(0, |history| history.borrow().len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_request::model::{RequestSpec, ResponseSummary};
    use gpui::TestAppContext;

    fn shell_on_main(dir: &std::path::Path, cx: &mut TestAppContext) -> gpui::WindowHandle<Shell> {
        let window = shell_on_canvas(dir, cx);
        window
            .update(cx, |shell, _, cx| {
                shell.active_chat = "main".into();
                let main: halterio_proto::Chat = serde_json::from_value(serde_json::json!({
                    "id": "main", "deviceId": "local", "cwd": "/tmp/main",
                    "archived": false, "createdAt": Utc::now(),
                }))
                .unwrap();
                shell.state.update(cx, |state, cx| {
                    state.chats = vec![main];
                    state.selected_chat = Some("main".into());
                    cx.notify();
                });
            })
            .unwrap();
        cx.run_until_parked();
        window
    }

    /// A shell on the new-session canvas: no session selected.
    fn shell_on_canvas(dir: &std::path::Path, cx: &mut TestAppContext) -> gpui::WindowHandle<Shell> {
        cx.update(|cx| {
            halterio_editor::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
            settings::init(settings::UiSettings::default(), dir, cx);
        });
        let window = cx.add_window(|_, cx| {
            let state = cx.new(|_| AppState::new());
            Shell::new(
                state,
                EngineBootConfig {
                    data_dir: dir.into(),
                    ipc_port: 0,
                    edge_url: "http://127.0.0.1:1".into(),
                    edge_token: None,
                    org_id: None,
                    workos_client_id: None,
                    default_harness: halterio_proto::HarnessId::Mock,
                },
                cx,
            )
        });
        cx.run_until_parked();
        window
    }

    #[gpui::test]
    fn add_to_chat_on_the_new_session_canvas_reaches_its_composer(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = shell_on_canvas(dir.path(), cx);
        let spec = RequestSpec {
            method: "GET".into(),
            url: "localhost:3000/health".into(),
            headers: String::new(),
            body: String::new(),
        };
        let response = ResponseSummary {
            status: 204,
            reason: "No Content".into(),
            elapsed: std::time::Duration::from_millis(3),
            size: 0,
            truncated: false,
            incomplete: false,
            headers: Vec::new(),
            body: Vec::new(),
        };
        window
            .update(cx, |shell, window, cx| {
                assert!(shell.active_chat.is_empty());
                shell.add_request_surface(window, cx);
                let (panel, _) = shell.request_tabs.panels.values().next().unwrap();
                let panel = panel.clone();
                panel.update(cx, |panel, cx| {
                    panel.fixture_show(spec, response, window, cx);
                    panel.add_to_chat(cx);
                });
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                let raw = shell.composer.read(cx).input.read(cx).text().to_string();
                assert_eq!(
                    crate::composer::paste_card_labels(&raw),
                    ["HTTP request · GET /health · 204"],
                    "{raw}"
                );
            })
            .unwrap();
    }

    fn request_tabs(shell: &Shell) -> Vec<u64> {
        shell
            .right_tabs
            .get("main")
            .into_iter()
            .flatten()
            .filter_map(|tab| match tab {
                RightSurface::Request(id) => Some(*id),
                _ => None,
            })
            .collect()
    }

    #[gpui::test]
    fn add_to_chat_stages_a_redacted_card_and_history_outlives_the_tab(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = shell_on_main(dir.path(), cx);
        let spec = RequestSpec {
            method: "POST".into(),
            url: "localhost:3000/api/login?token=tok-1".into(),
            headers: "Authorization: Bearer sk-2\nContent-Type: application/json".into(),
            body: r#"{"user":"ada","password":"pw-3"}"#.into(),
        };
        let response = ResponseSummary {
            status: 200,
            reason: "OK".into(),
            elapsed: std::time::Duration::from_millis(12),
            size: 17,
            truncated: false,
            incomplete: false,
            headers: vec![
                ("content-type".into(), "application/json".into()),
                ("set-cookie".into(), "sid=s-4".into()),
            ],
            body: br#"{"ok":true,"token":"at-5"}"#.to_vec(),
        };
        window
            .update(cx, |shell, window, cx| {
                shell.add_request_surface(window, cx);
                let id = request_tabs(shell)[0];
                assert_eq!(shell.resolved_right_active(cx), RightSurface::Request(id));
                let panel = shell.request_tabs.panels[&id].0.clone();
                panel.update(cx, |panel, cx| {
                    panel.fixture_show(spec.clone(), response.clone(), window, cx);
                    panel.add_to_chat(cx);
                });
                assert_eq!(
                    shell.request_tab_title(id, cx).unwrap().as_ref(),
                    "POST /api/login"
                );
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, window, cx| {
                let raw = shell.composer.read(cx).input.read(cx).text().to_string();
                assert_eq!(
                    crate::composer::paste_card_labels(&raw),
                    ["HTTP request · POST /api/login · 200"],
                    "{raw}"
                );
                let sent = crate::composer::expand_paste_cards(&raw).into_owned();
                assert!(
                    sent.contains("POST http://localhost:3000/api/login?token=[redacted]"),
                    "{sent}"
                );
                assert!(sent.contains("\"ok\": true"), "{sent}");
                for secret in ["tok-1", "sk-2", "pw-3", "s-4", "at-5"] {
                    assert!(!sent.contains(secret), "{secret} leaked: {sent}");
                }
                // Closing the tab keeps the session's history for the next one.
                let id = request_tabs(shell)[0];
                shell.close_right_surface(RightSurface::Request(id), window, cx);
                assert!(request_tabs(shell).is_empty());
                assert!(!shell.request_tabs.panels.contains_key(&id));
                assert_eq!(shell.request_history_len("main"), 1);
                shell.add_request_surface(window, cx);
                assert_ne!(request_tabs(shell), [id]);
            })
            .unwrap();
        cx.run_until_parked();
    }
}
