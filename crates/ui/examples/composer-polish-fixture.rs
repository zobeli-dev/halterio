//! Composer polish (IM-polish): a conversation above the composer.
//!
//! - Default: a sentence of the answer is selected and right-clicked: the
//!   menu offers Copy, "Copy as Markdown", "Copy as plain text", "Add to
//!   message", "Ask in a side chat" and "New session"; the composer holds a
//!   182-line paste collapsed into a card.
//! - `HALTERIO_POLISH_VIEW=comment`: "Add to message" chosen, its comment box
//!   open.
//! - `HALTERIO_POLISH_VIEW=copy`: words around inline code are selected and
//!   copied with the menu's Copy, onto the real clipboard (HTML and plain
//!   text on macOS).
//! - `HALTERIO_POLISH_VIEW=preview`: the card's preview is open.
//! - `HALTERIO_POLISH_VIEW=quote`: two selections added to the message with
//!   "Add to message", a few words and a paragraph (with a comment), each a
//!   quote chip. `quote-preview` opens the paragraph's chip.
//! - `HALTERIO_POLISH_VIEW=bug` (H16): two bugs in the Hive, and the menu's
//!   "Hand to a bug…" page open with them. `bug-menu` shows the menu itself,
//!   with "Hand to a bug…" after "New session".
//! - `HALTERIO_POLISH_BENCH=1`: times keystrokes in the composer (update plus
//!   a full frame) with an empty prompt, beside a 400-line paste kept as text
//!   (what happens without cards) and beside the same paste as a card, prints
//!   the numbers and quits.
//!
//! `HALTERIO_PALETTE_LIGHT` shows the light appearance. Nothing is sent.
//!
//! `cargo run -p halterio-ui --example composer-polish-fixture --features composer-polish-fixture`
use std::time::{Duration, Instant};

use gpui::{
    AppContext, Bounds, Context, Entity, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use halterio_doc::{MessagePart, MessageRole, MessageStatus, SessionMessageEntry};
use halterio_ui::*;

struct Fixture {
    transcript: Entity<transcript::Transcript>,
    composer: Entity<composer::Composer>,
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
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .px(px(24.0))
                    .child(self.transcript.clone()),
            )
            .child(self.composer.clone())
    }
}

fn entry(id: &str, role: MessageRole, text: &str) -> SessionMessageEntry {
    SessionMessageEntry {
        id: id.into(),
        role,
        parts: vec![MessagePart::Text {
            id: format!("{id}-text"),
            text: text.into(),
        }],
        created_at: 1_789_000_000_000,
        device_id: "local".into(),
        status: (role == MessageRole::Assistant).then_some(MessageStatus::Complete),
        continuation_of: None,
        duration_ms: None,
    }
}

const SELECTED: &str = "the retry loop never resets its backoff after a success";
/// What `HALTERIO_POLISH_VIEW=copy` selects and copies: words around code.
const COPIED: &str = "In crates/sync/src/worker.rs, the retry loop";
/// The answer's second paragraph, as the selection copies it.
const QUOTED_PARAGRAPH: &str = "The fix is one line: set `backoff = Backoff::initial()` when a \
    push succeeds.\nI also added a test that pushes after a failure and checks the wait \
    drops back to 250 ms.";

fn conversation() -> Vec<SessionMessageEntry> {
    vec![
        entry(
            "u1",
            MessageRole::User,
            "The sync worker gets slower every hour. Can you find out why?",
        ),
        entry(
            "a1",
            MessageRole::Assistant,
            &format!(
                "I found it. In `crates/sync/src/worker.rs`, {SELECTED}, so after one \
                 failed push every later push waits the full 30 seconds.\n\n\
                 The fix is one line: set `backoff = Backoff::initial()` when a push \
                 succeeds. I also added a test that pushes after a failure and checks \
                 the wait drops back to 250 ms."
            ),
        ),
    ]
}

fn log(lines: usize) -> String {
    (1..=lines)
        .map(|n| {
            format!(
                "2026-11-14T10:{:02}:{:02}Z sync[{n}] push {n} took {} ms (backoff {} ms)\n",
                n / 60 % 60,
                n % 60,
                180 + n * 7 % 90,
                250 * (1 << (n % 7))
            )
        })
        .collect()
}

/// Two bugs in the Hive, Checkout and Scout, beside the fixture's session.
fn hive_bugs(state: &mut state::AppState) {
    for (id, title) in [("fixture", "Fix the sync worker"), ("checkout", "Checkout"), ("scout", "Scout")] {
        state.chats.push(
            serde_json::from_value(serde_json::json!({
                "id": id, "title": title, "deviceId": "local", "archived": false,
                "createdAt": "2026-11-20T09:00:00Z",
            }))
            .unwrap(),
        );
    }
    state.sidebar_preferences.hive = [("checkout", "ant", "09:00"), ("scout", "moth", "10:00")]
        .into_iter()
        .map(|(id, species, at)| {
            serde_json::from_value(serde_json::json!({
                "sessionId": id, "species": species, "createdAt": format!("2026-11-20T{at}:00Z"),
            }))
            .unwrap()
        })
        .collect();
}

fn wait(cx: &gpui::AsyncApp, ms: u64) -> gpui::Task<()> {
    cx.background_executor().timer(Duration::from_millis(ms))
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    let view = std::env::var("HALTERIO_POLISH_VIEW").unwrap_or_default();
    let bench = std::env::var_os("HALTERIO_POLISH_BENCH").is_some();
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
            let state = cx.new(|_| state::AppState::new());
            if view.starts_with("bug") {
                state.update(cx, |state, _| hive_bugs(state));
            }
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(860.), px(560.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        let transcript =
                            cx.new(|cx| transcript::Transcript::new(state.clone(), cx));
                        transcript.update(cx, |transcript, cx| {
                            transcript.fixture_conversation(conversation(), cx)
                        });
                        let composer = cx.new(|cx| composer::Composer::new(state, cx));
                        if view.starts_with("quote") {
                            composer.update(cx, |composer, cx| {
                                composer.fixture_quote(
                                    "Is this why it slows down?",
                                    &[
                                        (SELECTED, ""),
                                        (QUOTED_PARAGRAPH, "Is 250 ms the right floor?"),
                                    ],
                                    view == "quote-preview",
                                    cx,
                                )
                            });
                        } else if !bench {
                            composer.update(cx, |composer, cx| {
                                composer.fixture_paste_text(
                                    "Here’s the log from last night: ",
                                    &log(182),
                                    " Does it match?",
                                    view == "preview",
                                    cx,
                                )
                            });
                        }
                        cx.new(|_| Fixture {
                            transcript,
                            composer,
                        })
                    },
                )
                .expect("open the composer polish fixture");
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            cx.activate(true);
            cx.spawn(async move |cx| {
                wait(cx, 600).await;
                let Ok((transcript, composer)) = window.read_with(cx, |fixture, _| {
                    (fixture.transcript.clone(), fixture.composer.clone())
                }) else {
                    return;
                };
                if !bench {
                    if view.is_empty() || view.starts_with("bug") || view == "comment" || view == "copy" {
                        let (needle, action) = match view.as_str() {
                            "comment" => (SELECTED, Some(transcript::FIXTURE_COMMENT)),
                            "copy" => (COPIED, Some(0)),
                            "bug" => (SELECTED, Some(transcript::FIXTURE_HAND_TO_BUG)),
                            _ => (SELECTED, None),
                        };
                        for _ in 0..20 {
                            if transcript.update(cx, |t, cx| t.fixture_select(needle, action, cx)) {
                                break;
                            }
                            wait(cx, 100).await;
                        }
                    }
                    return;
                }
                let any: gpui::AnyWindowHandle = window.into();
                let pasted = log(400);
                let cases = [
                    ("empty prompt", String::new()),
                    ("400-line paste as text", pasted.clone()),
                    (
                        "400-line paste as a card, typing on its line",
                        composer::fixture_card_link(&pasted),
                    ),
                    (
                        "400-line paste as a card, typing on the next line",
                        format!("{}\n", composer::fixture_card_link(&pasted)),
                    ),
                ];
                for (label, prompt) in cases {
                    let _ = composer.update(cx, |c, cx| c.fixture_set_text(&prompt, cx));
                    let _ = any.update(cx, |_, w, cx| {
                        w.refresh();
                        w.draw(cx).clear();
                    });
                    wait(cx, 200).await;
                    let mut updates = Vec::new();
                    let mut frames = Vec::new();
                    for ch in "the backoff resets now, please check".chars() {
                        let _ = any.update(cx, |_, w, cx| {
                            let started = Instant::now();
                            composer.update(cx, |c, cx| c.fixture_type(&ch.to_string(), w, cx));
                            updates.push(started.elapsed());
                            let started = Instant::now();
                            w.refresh();
                            w.draw(cx).clear();
                            frames.push(started.elapsed());
                        });
                        wait(cx, 16).await;
                    }
                    let median = |times: &mut Vec<Duration>| {
                        times.sort();
                        times[times.len() / 2]
                    };
                    println!(
                        "keystroke ({label}): {} keys, update median {:?}, frame median {:?}, \
                         worst update {:?}",
                        updates.len(),
                        median(&mut updates.clone()),
                        median(&mut frames),
                        updates.iter().max().unwrap()
                    );
                }
                let _ = cx.update(|cx| cx.quit());
            })
            .detach();
        });
    Ok(())
}
