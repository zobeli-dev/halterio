//! A subagent's tab with its Stop row: a Claude Code subagent that is still
//! working. `--state` picks the row: `live` (default), `stopping` (a stop on
//! its way), `failed` (the stop came back with an error) or `done` (the
//! subagent finished: no row). `--harness codex` shows a Codex subagent,
//! `--harness cursor` an agent without per-subagent Stop (no row).
//! `HALTERIO_PALETTE_LIGHT` shows the light appearance. No engine runs and
//! nothing is sent.
//!
//! `cargo run -p halterio-ui --example subagent-controls-fixture --features subagent-controls-fixture`
use gpui::{
    AppContext, Bounds, Context, Entity, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use halterio_doc::{MessagePart, MessageRole, MessageStatus, SessionMessageEntry};
use halterio_proto::{HarnessId, ToolCall};
use halterio_ui::subagent_controls::SubagentControls;
use halterio_ui::transcript::Transcript;
use halterio_ui::*;

const CHAT: &str = "fixture-chat";
const DOC: &str = "fixture-chat--sub--toolu_fixture";
const DEVICE: &str = "dev-laptop";

struct Fixture {
    controls: Entity<SubagentControls>,
    transcript: Entity<Transcript>,
}

impl Render for Fixture {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx).clone();
        div()
            .size_full()
            .bg(theme.surface)
            .text_color(theme.text)
            .font_family(theme.font_sans.clone())
            .flex()
            .flex_col()
            .child(self.controls.clone())
            .child(div().flex_1().min_h_0().child(self.transcript.clone()))
    }
}

fn entry(
    id: &str,
    role: MessageRole,
    parts: Vec<MessagePart>,
    status: MessageStatus,
) -> SessionMessageEntry {
    SessionMessageEntry {
        id: id.into(),
        role,
        parts,
        created_at: chrono::Utc::now().timestamp_millis(),
        device_id: DEVICE.into(),
        status: Some(status),
        continuation_of: None,
        duration_ms: None,
    }
}

fn text(id: &str, text: &str) -> MessagePart {
    MessagePart::Text {
        id: id.into(),
        text: text.into(),
    }
}

fn shell(id: &str, command: &str, resolved: bool) -> MessagePart {
    serde_json::from_value(serde_json::json!({
        "kind": "tool",
        "id": id,
        "call": serde_json::to_value(ToolCall::Exec { command: command.into() }).unwrap(),
        "resolved": resolved,
    }))
    .unwrap()
}

fn transcript(done: bool) -> Vec<SessionMessageEntry> {
    vec![
        entry(
            "u-1",
            MessageRole::User,
            vec![text(
                "u-1-t",
                "Run the doc tests in a loop and report each failure with its seed.",
            )],
            MessageStatus::Complete,
        ),
        entry(
            "a-1",
            MessageRole::Assistant,
            vec![
                text("a-1-t1", "Starting the loop over `crates/doc`.\n\n"),
                shell("a-1-s1", "cargo test -p halterio-doc", true),
                text(
                    "a-1-t2",
                    "Run 1 passed. Run 2 failed on `fold_keeps_the_byte_cap` with seed 4127; \
                     re-running that seed to see whether it repeats.\n\n",
                ),
                shell(
                    "a-1-s2",
                    "HALTERIO_SEED=4127 cargo test -p halterio-doc fold_keeps_the_byte_cap",
                    done,
                ),
            ],
            if done {
                MessageStatus::Complete
            } else {
                MessageStatus::Streaming
            },
        ),
    ]
}

fn argument(name: &str) -> Option<String> {
    let mut args = std::env::args();
    args.find(|arg| arg == name)?;
    args.next()
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    let name = argument("--state").unwrap_or_else(|| "live".into());
    let harness = match argument("--harness").as_deref() {
        Some("codex") => HarnessId::Codex,
        Some("cursor") => HarnessId::Cursor,
        _ => HarnessId::ClaudeCode,
    };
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
            history::init(
                settings.git_history_columns,
                settings.git_history_column_widths,
                settings.git_history_column_order,
                settings.git_history_author_display,
                cx,
            );
            composer::init(cx, settings.composer_send_behavior);
            app_menus::init(cx);
            let done = name == "done";
            let state = cx.new(|_| {
                let mut state = state::AppState::new();
                state.local_device_id = Some(DEVICE.into());
                state.chats = vec![
                    serde_json::from_value(serde_json::json!({
                        "id": CHAT, "deviceId": DEVICE, "title": "Fix the fold",
                        "archived": false, "createdAt": chrono::Utc::now(),
                    }))
                    .unwrap(),
                ];
                state.selected_chat = Some(CHAT.into());
                state.set_subagent_snapshot(DOC.into(), transcript(done));
                state
            });
            cx.open_window(
                WindowOptions {
                    window_background: theme::Theme::of(cx).window_background_appearance(),
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        gpui::point(px(40.), px(40.)),
                        size(px(560.), px(460.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| {
                    let controls = cx.new(|cx| {
                        let mut controls =
                            SubagentControls::new(state.clone(), DOC.into(), Some(harness), cx);
                        match name.as_str() {
                            "stopping" => controls.fixture_state(true, None),
                            "failed" => controls.fixture_state(
                                false,
                                Some("Couldn’t stop the subagent: its computer is offline."),
                            ),
                            _ => {}
                        }
                        controls
                    });
                    let transcript =
                        cx.new(|cx| Transcript::for_doc(state.clone(), DOC.into(), !done, cx));
                    cx.new(|_| Fixture {
                        controls,
                        transcript,
                    })
                },
            )
            .expect("open the subagent controls fixture");
            cx.activate(true);
            cx.on_window_closed(|cx, _| cx.quit()).detach();
        });
    Ok(())
}
