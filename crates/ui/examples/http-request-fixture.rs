//! The Request tab (IM46), isolated, with a canned response: nothing is sent.
//! HALTERIO_REQUEST picks the state: `response` (default: a POST and its JSON
//! answer), `headers` (the same, on the Headers view), `redirect` (a 302
//! shown, not followed), `history` (the session's recent requests), `failed`
//! or `empty` (a new tab). HALTERIO_PALETTE_LIGHT shows the light appearance.
//! On Linux take the X display (gpui can't read a frame back there).
//!
//! `cargo run -p halterio-ui --example http-request-fixture --features ui-fixture`
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AppContext, Bounds, Context, Entity, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use halterio_ui::http_request::model::{RequestHistory, RequestSpec, ResponseSummary};
use halterio_ui::http_request::{RequestPanel, ServerChoice};
use halterio_ui::*;

fn spec(method: &str, url: &str, headers: &str, body: &str) -> RequestSpec {
    RequestSpec {
        method: method.into(),
        url: url.into(),
        headers: headers.into(),
        body: body.into(),
    }
}

fn response(status: u16, reason: &str, headers: &[(&str, &str)], body: &str) -> ResponseSummary {
    ResponseSummary {
        status,
        reason: reason.into(),
        elapsed: Duration::from_millis(38),
        size: body.len(),
        truncated: false,
        incomplete: false,
        headers: headers
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        body: body.as_bytes().to_vec(),
    }
}

/// The pane's background under the tab, as the shell's surface pane draws it.
struct Pane(Entity<RequestPanel>);

impl Render for Pane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(theme::Theme::of(cx).panel_bg())
            .child(self.0.clone())
    }
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    let state_name = std::env::var("HALTERIO_REQUEST").unwrap_or_else(|_| "response".into());
    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
            gpui_tokio::init(cx);
            halterio_editor::init(cx);
            let settings = settings::UiSettings::default();
            settings::init(settings.clone(), data.clone(), cx);
            let fonts = typography::register_fonts(cx);
            typography::init(
                settings.ui_font_family.clone(),
                settings.ui_font_size,
                settings.terminal_font_family.clone(),
                settings.terminal_font_size,
                settings.code_font_family.clone(),
                settings.code_font_size,
                fonts,
                cx,
            );
            theme_library::init(data.clone(), cx);
            appearance::init(
                if std::env::var_os("HALTERIO_PALETTE_LIGHT").is_some() {
                    appearance::AppearanceMode::Light
                } else {
                    appearance::AppearanceMode::Dark
                },
                settings.theme_selection,
                settings.accent,
                settings.surface,
                cx,
            );
            let state_name = state_name.clone();
            cx.open_window(
                WindowOptions {
                    window_background: theme::Theme::of(cx).window_background_appearance(),
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        gpui::point(px(40.), px(40.)),
                        size(px(460.), px(760.)),
                    ))),
                    ..Default::default()
                },
                move |window, cx| {
                    let panel = cx.new(|cx| {
                        let history = Rc::new(RefCell::new(RequestHistory::default()));
                        let mut panel = RequestPanel::new(history.clone(), window, cx);
                        panel.set_servers(
                            vec![
                                ServerChoice {
                                    label: "localhost:5173 · Vite".into(),
                                    url: "http://web.fieldnotes.localhost:7331/".into(),
                                },
                                ServerChoice {
                                    label: "localhost:3000 · Node HTTP server".into(),
                                    url: "http://api.fieldnotes.localhost:7331/".into(),
                                },
                            ],
                            cx,
                        );
                        let post = spec(
                            "POST",
                            "http://api.fieldnotes.localhost:7331/api/notes",
                            "Content-Type: application/json\nAuthorization: Bearer sk-fixture",
                            "{\n  \"title\": \"Field trip\",\n  \"tags\": [\"walk\", \"birds\"]\n}",
                        );
                        let created = response(
                            201,
                            "Created",
                            &[
                                ("content-type", "application/json; charset=utf-8"),
                                ("location", "/api/notes/42"),
                                ("set-cookie", "sid=fixture; HttpOnly"),
                                ("x-request-id", "7f3a9c"),
                                ("date", "Fri, 20 Nov 2026 14:02:11 GMT"),
                            ],
                            r#"{"id":42,"title":"Field trip","tags":["walk","birds"],"createdAt":"2026-11-20T14:02:11Z","author":{"id":7,"name":"Ada"}}"#,
                        );
                        match state_name.as_str() {
                            "empty" => {}
                            "failed" => {
                                panel.load(
                                    &spec("GET", "localhost:4000/health", "", ""),
                                    window,
                                    cx,
                                );
                                panel.fixture_fail(
                                    "Couldn’t connect to localhost:4000. Check that the server is running.",
                                    cx,
                                );
                            }
                            "redirect" => panel.fixture_show(
                                spec("GET", "http://web.fieldnotes.localhost:7331/account", "", ""),
                                response(
                                    302,
                                    "Found",
                                    &[("location", "/login?next=%2Faccount"), ("content-length", "0")],
                                    "",
                                ),
                                window,
                                cx,
                            ),
                            "history" => {
                                for (method, path, status) in [
                                    ("GET", "/api/notes", Some(200)),
                                    ("DELETE", "/api/notes/41", Some(404)),
                                    ("GET", "/health", None),
                                ] {
                                    history.borrow_mut().record(
                                        spec(
                                            method,
                                            &format!("http://api.fieldnotes.localhost:7331{path}"),
                                            "",
                                            "",
                                        ),
                                        status,
                                    );
                                }
                                panel.fixture_show(post, created, window, cx);
                                panel.fixture_show_history(cx);
                            }
                            other => {
                                panel.fixture_show(post, created, window, cx);
                                if other == "headers" {
                                    panel.fixture_show_headers(cx);
                                }
                            }
                        }
                        panel
                    });
                    cx.new(|_| Pane(panel))
                },
            )
            .expect("open the Request fixture");
            cx.activate(true);
        });
    Ok(())
}
