//! The prompt library (IM21), centered over the window like the command
//! palette, opened from a session's composer.
//!
//! - Default: no query; a prompt sent with an image is selected, its chip
//!   drawn as in the conversation, and the preview says Insert brings the
//!   image back. Starred prompts list first; a `/goal` prompt shows its
//!   command chip.
//! - `HALTERIO_LIBRARY_VIEW=query`: the query "login test", the second
//!   match selected.
//! - `HALTERIO_LIBRARY_VIEW=gone`: the image prompt, its upload no longer
//!   readable.
//! - `HALTERIO_LIBRARY_VIEW=inserted`: the composer after Insert of the image
//!   prompt: the text with its image chip, the image staged under it.
//! - `HALTERIO_LIBRARY_VIEW=project`: "This project" on.
//! - `HALTERIO_LIBRARY_VIEW=empty`: a library with nothing in it.
//! - `HALTERIO_LIBRARY_VIEW=narrow`: a narrow window, the preview under the
//!   list.
//! - `HALTERIO_LIBRARY_BENCH=1`: fills the library to its 5,000-prompt cap,
//!   times each keystroke of a query in the library's search (the search
//!   plus a full frame), prints the numbers and quits.
//!
//! `HALTERIO_PALETTE_LIGHT` shows the light appearance. Nothing is sent.
//!
//! `cargo run -p halterio-ui --example prompt-library-fixture --features prompt-library-fixture`
use std::time::{Duration, Instant};

use gpui::{
    AppContext, Bounds, Context, Entity, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use halterio_ui::prompt_library::store::{self, Prompt, Step};
use halterio_ui::*;

struct Fixture {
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
            .child(div().flex_1().min_h_0())
            .child(self.composer.clone())
    }
}

const HOUR: i64 = 3_600_000;

/// (text, hours ago, session, project, attachments, starred)
const PROMPTS: &[(&str, i64, &str, &str, u32, bool)] = &[
    (
        "Run the login test 50 times in a loop and tell me how often it fails. If it's \
         flaky, find out why before you change anything.",
        2,
        "s-login",
        "halterio",
        0,
        false,
    ),
    (
        "Review the diff on this branch like a strict senior reviewer. List real bugs \
         first, then risky changes, then style. Skip anything a formatter would fix.\n\n\
         For each bug say:\n- the file and line\n- what goes wrong, with an input that \
         shows it\n- the smallest fix\n\nDon’t change code yet.",
        30,
        "s-review",
        "halterio",
        0,
        true,
    ),
    (
        "The login test fails on CI but passes here. Compare the two environments \
         (env vars, timezone, locale, test order) and make the test independent of them.\n\n\
         Then run the whole auth suite twice with a random order and show me both results.",
        5,
        "s-login",
        "halterio",
        2,
        false,
    ),
    (
        "Write the changelog entry for this PR: one bold sentence, then two plain ones.",
        26,
        "s-changelog",
        "site",
        0,
        false,
    ),
    (
        "Bump the version to 0.7.0 everywhere it appears and update the lockfiles.",
        80,
        "s-release",
        "halterio",
        0,
        false,
    ),
    (
        "Check the landing page on a phone-sized viewport and fix anything that wraps \
         badly.",
        200,
        "s-site",
        "site",
        1,
        false,
    ),
    (
        "Add a login test for an expired session token: the app should send the user \
         back to Sign in with a message, not a blank page.",
        300,
        "s-login",
        "halterio",
        0,
        true,
    ),
];

fn chat(id: &str, title: &str, space: &str) -> halterio_proto::Chat {
    serde_json::from_value(serde_json::json!({
        "id": id, "deviceId": "local", "title": title, "cwd": "/tmp", "spaceId": space,
        "archived": false, "createdAt": chrono::Utc::now(),
    }))
    .expect("chat")
}

fn space(id: &str, name: &str) -> halterio_proto::Space {
    serde_json::from_value(serde_json::json!({
        "id": id, "deviceId": "local", "path": format!("/src/{name}"),
        "createdAt": chrono::Utc::now(),
    }))
    .expect("space")
}

fn seed(data: &std::path::Path, bench: bool) {
    let file = store::path(data);
    let now = chrono::Utc::now().timestamp_millis();
    let mut library = store::Library::default();
    if bench {
        let words = [
            "login",
            "test",
            "review",
            "diff",
            "branch",
            "release",
            "changelog",
            "flaky",
            "sidebar",
            "composer",
            "engine",
            "sync",
            "cloud",
            "build",
            "fix",
            "docs",
        ];
        for n in 0..store::CAP {
            let text: String = (0..60)
                .map(|w| words[(n * 7 + w * 3) % words.len()])
                .collect::<Vec<_>>()
                .join(" ");
            let mut prompt = Prompt::sent(&format!("{n}: {text}"), now - n as i64 * 60_000);
            prompt.chat_id = Some(["s-login", "s-review", "s-site"][n % 3].into());
            prompt.project_id = Some(if n % 3 == 2 { "site" } else { "halterio" }.into());
            prompt.starred = n % 97 == 0;
            library.apply(Step::Add(prompt));
        }
    } else {
        for (text, hours, chat, project, attachments, starred) in PROMPTS {
            let mut prompt = Prompt::sent(text, now - hours * HOUR);
            prompt.chat_id = Some((*chat).into());
            prompt.project_id = Some((*project).into());
            prompt.attachments = *attachments;
            prompt.starred = *starred;
            library.apply(Step::Add(prompt));
        }
        for prompt in [image_prompt(now), goal_prompt(now), card_prompt(now)] {
            library.apply(Step::Add(prompt));
        }
    }
    store::rewrite(&file, &library).expect("seed the library");
}

const IMAGE_PROMPT: &str = "What is this? It showed up in the sidebar after the last merge.";

/// A prompt sent with an image, its chip in the text.
fn image_prompt(now: i64) -> Prompt {
    let chip = halterio_proto::attachment_mentions::attachment_mention_link(1, None);
    let mut prompt = Prompt::sent(&format!("{chip} {IMAGE_PROMPT}"), now - HOUR);
    prompt.chat_id = Some("s-login".into());
    prompt.project_id = Some("halterio".into());
    prompt.attachments = 1;
    prompt.hosts = vec!["local".into()];
    prompt.files = vec![store::SavedFile {
        upload: "pending://a1b2c3d4/Image 1.png".into(),
        chip: Some(1),
    }];
    prompt
}

/// A prompt that ran a command.
fn goal_prompt(now: i64) -> Prompt {
    let command = halterio_proto::invocation::Invocation::Command {
        name: "goal".into(),
    }
    .link();
    let mut prompt = Prompt::sent(
        &format!("{command} Ship 0.7 with the release notes and a green CI run"),
        now - 3 * HOUR / 2,
    );
    prompt.chat_id = Some("s-release".into());
    prompt.project_id = Some("halterio".into());
    prompt
}

/// A prompt sent with a paste card, kept as the card.
fn card_prompt(now: i64) -> Prompt {
    let id = "feedfacecafe0001";
    let pasted: String = (1..=182)
        .map(|n| {
            format!(
                "2026-11-14T10:{:02}:00Z sync push {n} waited 30000 ms\n",
                n % 60
            )
        })
        .collect();
    let mut prompt = Prompt::sent(
        &format!("[Pasted text · 182 lines](halterio-paste:{id}) Does this match the backoff bug?"),
        now - 4 * HOUR,
    );
    prompt.chat_id = Some("s-review".into());
    prompt.project_id = Some("halterio".into());
    prompt.pastes.insert(id.into(), pasted);
    prompt
}

/// The image the image prompt was sent with: the app's own mark.
fn image_bytes() -> Vec<u8> {
    std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../dist/halterio.png"
    ))
    .expect("dist/halterio.png")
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
    let view = std::env::var("HALTERIO_LIBRARY_VIEW").unwrap_or_default();
    let bench = std::env::var_os("HALTERIO_LIBRARY_BENCH").is_some();
    if view != "empty" {
        seed(&data, bench);
    }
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
            prompt_library::init(&data, cx);
            prompt_library::panel::bind_keys(cx);
            let state = cx.new(|_| {
                let mut state = state::AppState::new();
                state.spaces = vec![space("halterio", "halterio"), space("site", "site")];
                state.chats = vec![
                    chat("s-login", "Fix the flaky login test", "halterio"),
                    chat("s-review", "Review the sync worker", "halterio"),
                    chat("s-changelog", "Changelog for 0.7", "site"),
                    chat("s-release", "Cut the 0.7.0 release", "halterio"),
                    chat("s-site", "Landing page on phones", "site"),
                ];
                state.selected_chat = Some("s-login".into());
                state.chats_synced = true;
                state
            });
            let width = if view == "narrow" { 560. } else { 1100. };
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(width), px(680.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        let composer = cx.new(|cx| composer::Composer::new(state, cx));
                        cx.new(|_| Fixture { composer })
                    },
                )
                .expect("open the prompt library fixture");
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            cx.activate(true);
            cx.spawn(async move |cx| {
                wait(cx, 300).await;
                let Ok(composer) = window.read_with(cx, |fixture, _| fixture.composer.clone())
                else {
                    return;
                };
                let Some(panel) =
                    composer.update(cx, |composer, cx| composer.fixture_prompt_library(cx))
                else {
                    eprintln!("the library didn't open");
                    return;
                };
                // The first open reads the file.
                wait(cx, 300).await;
                if !bench {
                    if view == "inserted" {
                        let now = chrono::Utc::now().timestamp_millis();
                        composer.update(cx, |composer, cx| {
                            composer.fixture_insert_library_prompt(
                                image_prompt(now),
                                image_bytes(),
                                cx,
                            )
                        });
                        return;
                    }
                    let (query, selected, project) = match view.as_str() {
                        "empty" => ("", 0, false),
                        "project" => ("", 1, true),
                        "query" => ("login test", 1, false),
                        // Starred first: the review and the login test, then
                        // the image prompt.
                        _ => ("", 2, false),
                    };
                    let read = match view.as_str() {
                        "gone" => Some(None),
                        "query" | "project" | "empty" => None,
                        _ => Some(Some(image_bytes())),
                    };
                    let _ = panel.update(cx, |panel, cx| {
                        panel.fixture_set(query, selected, project, cx);
                        if let Some(read) = read {
                            panel.fixture_read_back(read, cx);
                        }
                        println!("listed: {:?}", panel.listed(cx));
                    });
                    return;
                }
                let any: gpui::AnyWindowHandle = window.into();
                let mut updates = Vec::new();
                let mut frames = Vec::new();
                let mut typed = String::new();
                for ch in "review the flaky login".chars() {
                    typed.push(ch);
                    let query = typed.clone();
                    let _ = any.update(cx, |_, w, cx| {
                        let started = Instant::now();
                        panel.update(cx, |panel, cx| {
                            panel.fixture_set(&query, 0, false, cx);
                        });
                        updates.push(started.elapsed());
                        let started = Instant::now();
                        w.refresh();
                        w.draw(cx).clear();
                        frames.push(started.elapsed());
                    });
                    wait(cx, 16).await;
                }
                let count = panel.update(cx, |panel, cx| panel.listed(cx).len());
                let median = |times: &mut Vec<Duration>| {
                    times.sort();
                    times[times.len() / 2]
                };
                println!(
                    "library search over {} prompts: {} keys, search median {:?}, frame median \
                     {:?}, worst search {:?}, {count} matches at the end",
                    store::CAP,
                    updates.len(),
                    median(&mut updates.clone()),
                    median(&mut frames),
                    updates.iter().max().unwrap()
                );
                let _ = cx.update(|cx| cx.quit());
            })
            .detach();
        });
    Ok(())
}
