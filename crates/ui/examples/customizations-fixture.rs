//! Customizations (docs/customizations.md), isolated: every surface they
//! touch, with no engine.
//!
//! - Left: sidebar rows with a `.session-row` badge, the session title bar
//!   with a `#session-header` item, a composer pill with the reference
//!   `checkout-status` chip in `#chat-composer` (its service answered by a
//!   stub), the reference `gmt-clock` on the new-session canvas
//!   (`#new-session`), and a customization's `#panel`.
//! - Middle: what a customization draws in place of Halterio's own
//!   (`replace`): sidebar rows (one hands its row back by returning nil),
//!   the session's title, and the new-session heading with a picture from
//!   its folder (`ui.image`) and glyphs (`ui.icon`).
//! - Right: Settings → Customizations with one of each status (one that an
//!   update broke, with its "Fix with an agent"), and the approval window's
//!   content for one that waits.
//!
//! `HALTERIO_PALETTE_LIGHT` shows the light appearance; `--capture <dir>`
//! saves `customizations.png` there and quits (the window is 1720 × 1000:
//! a smaller screen cuts the picture off at its edges).
//!
//! `cargo run -p halterio-ui --example customizations-fixture --features customizations-fixture`
use std::rc::Rc;

use gpui::{
    AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Render, Styled, Window,
    WindowBounds, WindowOptions, div, px, size,
};
use halterio_ui::customizations::{Host, Item, RowRoom, approval::ApprovalView, checked};
use halterio_ui::*;
use serde_json::json;

const CHECKOUT_INIT: &str = include_str!("../../customize/examples/checkout-status/init.luau");
const CLOCK_INIT: &str = include_str!("../../customize/examples/gmt-clock/init.luau");

/// A second customization that only draws: a header item, a badge on rows
/// about tests, and a panel.
const FOCUS_INIT: &str = r##"
local started = 25
halterio.place { at = "#session-header", after = function(ctx)
  return ui.text { "Focus " .. started .. ":00", size = "xs", weight = "medium", color = "accent" }
end }
halterio.place { at = ".session-row", after = function(ctx)
  -- Rows of sessions about tests wear a badge.
  if not string.find(string.lower(ctx.session.title or ""), "test") then return nil end
  return ui.text { "tests", size = "xs", weight = "medium", color = "accent" }
end }
halterio.panel { title = "Focus", build = function(ctx)
  return ui.column { gap = 12,
    ui.text { "Focus on " .. (ctx.session and ctx.session.title or "nothing yet"), size = "lg", weight = "semibold" },
    ui.row { gap = 12,
      ui.stat { value = "25:00", label = "this block" },
      ui.stat { value = "3", label = "blocks today" },
    },
    ui.chart { type = "bar", height = 120, x = { "Mon", "Tue", "Wed", "Thu", "Fri" },
      series = { { name = "blocks", values = { 4, 6, 3, 5, 3 } } } },
  }
end }
"##;

/// A third one that draws in place of Halterio's own, and hides two parts.
const CALM_INIT: &str = r##"
halterio.hide { "#new-session-mark", ".session-row-agent" }
halterio.place { at = ".session-row", replace = function(ctx)
  -- nil hands the row back to Halterio's own lines.
  if string.find(ctx.session.title or "", "Profile") then return nil end
  local working = ctx.session.status == "working"
  return ui.row { gap = 8, align = "center",
    ui.icon { working and "play" or "chat", size = 12, color = ctx.row.selected and "accent" or "muted" },
    ui.text { ctx.session.title, size = "sm", truncate = true, grow = true },
    ui.icon { "branch", size = 11, color = "faint" },
    ui.text { ctx.session.branch or "", size = "xs", color = "muted", mono = true },
  }
end }
halterio.place { at = "#session-header", replace = function(ctx)
  return ui.row { gap = 6, align = "center",
    ui.icon { "target", size = 13, color = "accent" },
    ui.text { ctx.session.title, size = "sm", weight = "medium" },
    ui.text { "on " .. (ctx.session.branch or "?"), size = "xs", color = "muted" },
  }
end }
halterio.place { at = "#new-session", replace = function(ctx)
  return ui.column { gap = 8, align = "center",
    ui.image { "mark.svg", height = 44 },
    ui.text { "Good evening. What's next?", size = "xl", weight = "semibold" },
  }
end }
"##;

/// One that ran under Halterio 0.5.1 and names a node this Halterio lacks.
const WORD_COUNT_INIT: &str = r##"
halterio.place { at = "#chat-composer", after = function(ctx)
  return ui.badge { "words" }
end }
"##;

fn chat(id: &str, title: &str, cwd: &str, minutes_ago: i64) -> halterio_proto::Chat {
    let at = chrono::Utc::now() - chrono::TimeDelta::minutes(minutes_ago);
    serde_json::from_value(json!({
        "id": id,
        "deviceId": "dev-laptop",
        "title": title,
        "archived": false,
        "cwd": cwd,
        "branch": "main",
        "checkoutId": null,
        "config": null,
        "lastMessagePreview": null,
        "lastMessageAt": at,
        "createdAt": at,
    }))
    .unwrap()
}

fn item(raw: serde_json::Value) -> Item {
    Item {
        id: raw["id"].as_str().unwrap().to_owned(),
        name: raw["name"].as_str().unwrap_or("?").to_owned(),
        status: raw["status"].as_str().unwrap().to_owned(),
        hash: raw["hash"].as_str().unwrap_or("h").to_owned(),
        api: 1,
        dir: raw["dir"].as_str().map(std::path::PathBuf::from),
        raw,
    }
}

fn items() -> Vec<Item> {
    vec![
        item(json!({
            "id": "checkout-status", "name": "Checkout status", "status": "on", "hash": "a1",
            "description": "The session's branch, how far it is from its upstream, and how many files changed, beside the message box.",
            "capabilities": ["service", "commands"], "commands": ["git"],
            "asks": ["Run code in the background, with no window open", "Run programs on this computer as you"],
            "approved": true, "dir": "~/.halterio/customizations/checkout-status",
        })),
        item(json!({
            "id": "calm", "name": "Calm", "status": "on", "hash": "g1",
            "description": "Quieter sidebar rows, the branch in the title, and a greeting on the new-session canvas.",
            "capabilities": [], "asks": [], "dir": "~/.halterio/customizations/calm",
        })),
        item(json!({
            "id": "word-count", "name": "Word count", "status": "off", "hash": "d1",
            "error": "It worked with Halterio 0.5.1 and stopped working with this one: #chat-composer: unknown node 'badge'. Editing its files turns it back on.",
            "capabilities": [], "asks": [], "dir": "~/.halterio/customizations/word-count",
        })),
        item(json!({
            "id": "focus", "name": "Focus", "status": "on", "hash": "b1",
            "description": "A focus timer in the title bar, and a panel of today's blocks.",
            "capabilities": [], "asks": [], "dir": "~/.halterio/customizations/focus",
        })),
        item(json!({
            "id": "gmt-clock", "name": "GMT clock", "status": "on", "hash": "f1",
            "description": "A clock on the new-session canvas: GMT on a dial and in digits, the date, and the time here.",
            "capabilities": [], "asks": [], "dir": "~/.halterio/customizations/gmt-clock",
        })),
        item(json!({
            "id": "ci-status", "name": "CI status", "status": "waiting", "hash": "c1",
            "description": "The latest CI run of the session's branch, from GitHub.",
            "capabilities": ["service", "network"], "hosts": ["api.github.com"],
            "asks": ["Run code in the background, with no window open", "Reach the internet"],
            "digest": "sha256:fixture", "dir": "~/.halterio/customizations/ci-status",
        })),
        item(json!({
            "id": "shell-helper", "status": "broken", "hash": "e1",
            "error": "\"bash\" is a shell or an interpreter: a customization never runs one",
            "dir": "~/.halterio/customizations/shell-helper",
        })),
    ]
}

struct Fixture {
    state: Entity<state::AppState>,
    page: Entity<settings::customizations::CustomizationsPage>,
    approval: Entity<ApprovalView>,
}

impl Render for Fixture {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx).clone();
        let caption = |text: &'static str| {
            div()
                .text_size(px(11.0))
                .text_color(theme.text_faint)
                .child(text)
        };
        let rows = [("c1", "Fix the flaky sync test", "2m"), ("c2", "Draft release notes", "1h"), ("c3", "Profile cold start", "3h")];
        let mut sidebar = div().w(px(300.0)).flex().flex_col().gap(px(2.0)).child(caption("Sidebar rows · .session-row"));
        for (id, title, ago) in rows {
            let room = RowRoom { selected: id == "c1", compact: false, height: 18.0 };
            let badges = customizations::row_badges(&self.state, id, room, cx);
            sidebar = sidebar.child(
                div()
                    .h(px(30.0))
                    .px(px(10.0))
                    .rounded(px(8.0))
                    .bg(theme::ink(if id == "c1" { 0.06 } else { 0.0 }))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(12.5)).child(title))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .text_size(px(10.0))
                            .text_color(theme.text_muted)
                            .children(badges)
                            .child(ago),
                    ),
            );
        }
        let header = div()
            .h(px(36.0))
            .px(px(12.0))
            .rounded(px(8.0))
            .bg(theme::ink(0.03))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child("Fix the flaky sync test"),
            )
            .children(customizations::header_items(&self.state, cx));
        // In place of Halterio's own: each hook draws the replacement when
        // there is one, and its own lines otherwise.
        let mut replaced_rows = div()
            .w(px(300.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(caption("Sidebar rows, replaced · .session-row (the last hands its row back)"));
        for (id, title, ago) in rows {
            let room = RowRoom { selected: id == "c1", compact: false, height: 18.0 };
            let own = div()
                .h(px(18.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(div().flex_1().min_w_0().truncate().text_size(px(12.5)).child(title))
                .child(div().text_size(px(10.0)).text_color(theme.text_muted).child(ago))
                .into_any_element();
            replaced_rows = replaced_rows.child(
                div()
                    .h(px(30.0))
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(8.0))
                    .bg(theme::ink(if id == "c1" { 0.06 } else { 0.0 }))
                    .child(customizations::row_replacement(&self.state, id, room, cx).unwrap_or(own)),
            );
        }
        let replaced_header = div()
            .h(px(36.0))
            .px(px(12.0))
            .rounded(px(8.0))
            .bg(theme::ink(0.03))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .children(customizations::header_replacement(&self.state, cx))
            .children(customizations::header_items(&self.state, cx));
        let replaced_hero = div()
            .rounded(px(12.0))
            .bg(theme::ink(0.02))
            .py(px(12.0))
            .flex()
            .justify_center()
            .children(customizations::canvas_replacement(&self.state, cx));
        let hides = [
            halterio_customize::Element::NewSessionMark,
            halterio_customize::Element::NewSessionHeadline,
            halterio_customize::Element::SessionRowAgent,
        ]
        .map(|element| {
            format!(
                "{} {}",
                element.selector(),
                if customizations::hidden(element, cx) { "hidden" } else { "shown" }
            )
        })
        .join("  ·  ");
        let middle = div()
            .w(px(400.0))
            .p(px(20.0))
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(replaced_rows)
            .child(caption("Title bar, replaced · #session-header"))
            .child(replaced_header)
            .child(caption("New-session heading, replaced · #new-session (ui.image, ui.icon)"))
            .child(replaced_hero)
            .child(caption("Hidden parts · halterio.hide"))
            .child(div().text_size(px(11.5)).text_color(theme.text_muted).child(hides));
        let chips = customizations::composer_chips(&self.state, "c1", 16.0, 12.0, cx);
        let composer = div()
            .rounded(px(18.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.composer_surface_bg())
            .flex()
            .flex_col()
            .children(chips)
            .child(
                div()
                    .h(px(56.0))
                    .px(px(16.0))
                    .flex()
                    .items_center()
                    .text_size(px(13.0))
                    .text_color(theme.text_faint)
                    .child("Ask anything…"),
            );
        let canvas = div()
            .rounded(px(12.0))
            .bg(theme::ink(0.02))
            .flex()
            .justify_center()
            .children(customizations::canvas_views(&self.state, cx));
        let panel = div()
            .h(px(230.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .overflow_hidden()
            .child(customizations::panel_view(&self.state, "focus", cx));
        let left = div()
            .w(px(520.0))
            .p(px(20.0))
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(sidebar)
            .child(caption("Title bar · #session-header"))
            .child(header)
            .child(caption("Message box · #chat-composer (the reference checkout-status)"))
            .child(composer)
            .child(caption("New-session canvas · #new-session (the reference gmt-clock)"))
            .child(canvas)
            .child(caption("Right panel · #panel"))
            .child(panel);
        let right = div()
            .flex_1()
            .flex()
            .flex_col()
            .child(div().h(px(520.0)).child(self.page.clone()))
            .child(
                div()
                    .mx(px(24.0))
                    .h(px(420.0))
                    .rounded(px(14.0))
                    .border_1()
                    .border_color(theme.border)
                    .overflow_hidden()
                    .child(self.approval.clone()),
            );
        div()
            .size_full()
            .bg(theme.bg)
            .text_color(theme.text)
            .font_family(theme.font_sans.clone())
            .flex()
            .flex_row()
            .child(left)
            .child(middle)
            .child(right)
    }
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    let capture = std::env::args()
        .skip_while(|arg| arg != "--capture")
        .nth(1)
        .map(std::path::PathBuf::from);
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
            let state = cx.new(|_| {
                let mut s = state::AppState::new();
                s.local_device_id = Some("dev-laptop".into());
                s.chats = vec![
                    chat("c1", "Fix the flaky sync test", "/Users/me/halterio", 2),
                    chat("c2", "Draft release notes", "/Users/me/site", 60),
                    chat("c3", "Profile cold start", "/Users/me/halterio", 180),
                ];
                s.selected_chat = Some("c1".into());
                s
            });
            // The reference customization's service, answered as the engine
            // would for a checkout with two commits to push and three files.
            let stub: customizations::ServiceStub = Rc::new(|id, method, _args| match (id, method) {
                ("checkout-status", "status") => {
                    Ok(json!({ "branch": "fix/sync-flake", "ahead": 2, "behind": 0, "changed": 3 }))
                }
                _ => Err("unknown_method".into()),
            });
            // word-count passed under Halterio 0.5.1: failing the same code
            // now, it's one this update broke.
            let records = checked::Records::default().remembering("word-count", "d1", "0.5.1");
            let host = cx.new(|_| {
                Host::detached(state.clone())
                    .with_service_stub(stub)
                    .with_checked(records)
            });
            Host::install(host.clone(), cx);
            let mut pictures = std::collections::HashMap::new();
            pictures.insert(
                "mark.svg".to_owned(),
                std::sync::Arc::<[u8]>::from(include_bytes!("../../../dist/halterio-mark.svg").as_slice()),
            );
            host.update(cx, |host, cx| {
                host.set_items(items(), cx);
                host.load_source("checkout-status", "a1", CHECKOUT_INIT, cx);
                host.load_source("focus", "b1", FOCUS_INIT, cx);
                host.load_source("gmt-clock", "f1", CLOCK_INIT, cx);
                host.load_source_with(
                    "calm",
                    "g1",
                    CALM_INIT,
                    halterio_customize::window::Options {
                        api: 1,
                        assets: halterio_visual::Assets::new(pictures),
                        may_replace: true,
                    },
                    cx,
                );
                host.load_source("word-count", "d1", WORD_COUNT_INIT, cx);
            });
            let waiting = items().into_iter().find(|i| i.status == "waiting").unwrap();
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(1720.), px(1000.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        let page = cx.new(|cx| settings::customizations::CustomizationsPage::new(state.clone(), cx));
                        let approval = cx.new(|cx| ApprovalView::new(None, waiting, cx));
                        cx.new(|_| Fixture { state, page, approval })
                    },
                )
                .expect("open the customizations fixture");
            cx.activate(true);
            if let Some(dir) = capture.clone() {
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(2000))
                        .await;
                    let _ = std::fs::create_dir_all(&dir);
                    let window: gpui::AnyWindowHandle = window.into();
                    for _ in 0..3 {
                        let _ = window.update(cx, |_, w, cx| {
                            w.refresh();
                            w.draw(cx).clear();
                        });
                    }
                    let _ = window.update(cx, |_, w, cx| {
                        w.draw(cx).clear();
                        if let Ok(image) = w.render_to_image() {
                            image.save(dir.join("customizations.png")).ok();
                        }
                    });
                    cx.update(|cx| cx.quit());
                })
                .detach();
            }
        });
    Ok(())
}
