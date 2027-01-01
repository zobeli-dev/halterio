//! Dialogs an agent asks with (docs/design/agent-dialogs.md), in the real
//! app window over a made-up session: the card, the "Needs you" line and the
//! dialog. `--state` picks what is open: `choices` (default: options with
//! pictures, one picked), `approval`, `changes` ("Ask for changes" open),
//! `long` (eight questions), `missed` (the same, sent with only the first
//! answered), `answered`, `enlarged` (a picture at full size), or `chat` (nothing: the cards and the line).
//! `HALTERIO_PALETTE_LIGHT` shows the light appearance, `--width` and
//! `--height` set the window. `HALTERIO_FIXTURE_LARGE=1` uses the largest type
//! size. `--capture <dir>` saves a PNG. Only the generated pictures are served
//! over an in-memory RPC client. No engine starts or contacts a provider.
//!
//! `cargo run -p halterio-ui --example agent-dialog-fixture --features agent-dialog-fixture`
mod interaction_fixture;

use std::sync::Arc;

use base64::Engine as _;
use chrono::{TimeDelta, Utc};
use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px};
use halterio_doc::SessionMessageEntry;
use halterio_doc::dialog::{dialog_entry, done_entry};
use halterio_proto::dialogs::{
    Answer, Block, Choice, Dialog, DialogOutcome, OpenDialog, Picture, Response,
};
use halterio_rpc::{RpcError, RpcReply, RpcService, methods};
use halterio_ui::*;
use image::{Rgba, RgbaImage};
use serde_json::json;

const CHAT: &str = "agent-dialog";

/// A page with a cart, a total and a button at the bottom.
fn mockup(width: u32, height: u32, button: [u8; 4], round: bool, wide: bool) -> RgbaImage {
    let unit = height / 20;
    let (left, right) = if wide {
        (width / 8, width - width / 8)
    } else {
        (width / 2, width - width / 8)
    };
    let (top, bottom) = (height - unit * 5, height - unit * 2);
    let radius = if round { (bottom - top) / 2 } else { unit / 3 };
    let in_button = |x: u32, y: u32| {
        if !(left..right).contains(&x) || !(top..bottom).contains(&y) {
            return false;
        }
        let dx = (left + radius)
            .saturating_sub(x)
            .max((x + radius).saturating_sub(right - 1));
        let dy = (top + radius)
            .saturating_sub(y)
            .max((y + radius).saturating_sub(bottom - 1));
        dx * dx + dy * dy <= radius * radius
    };
    RgbaImage::from_fn(width, height, |x, y| {
        let line = y / unit;
        if in_button(x, y) {
            return Rgba(button);
        }
        let ink = match line {
            1 | 2 => (width / 8..width / 2).contains(&x),
            5 | 7 | 9 => {
                (width / 8..width * 5 / 8).contains(&x)
                    || (width * 6 / 8..width * 7 / 8).contains(&x)
            }
            _ => false,
        };
        if ink {
            Rgba([205, 208, 216, 255])
        } else {
            Rgba([250, 250, 252, 255])
        }
    })
}

/// A real engine also discovers local provider accounts and refreshes usage.
/// The fixture only needs to answer reads of the pictures it just drew.
#[derive(Default)]
struct Pictures(std::collections::HashMap<String, serde_json::Value>);

#[async_trait::async_trait]
impl RpcService for Pictures {
    async fn handle(&self, method: &str, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        if method != methods::READ_ATTACHMENT_CHUNK {
            return Err(RpcError::UnknownMethod(method.into()));
        }
        let path = params["path"].as_str().unwrap_or_default();
        self.0
            .get(path)
            .cloned()
            .map(RpcReply::Value)
            .ok_or_else(|| RpcError::Failed("Unknown fixture picture".into()))
    }
}

fn picture(pictures: &mut Pictures, name: &str, image: RgbaImage) -> anyhow::Result<Picture> {
    let path = format!("/fixture/{name}");
    let mut bytes = std::io::Cursor::new(Vec::new());
    image.write_to(&mut bytes, image::ImageFormat::Png)?;
    let data = base64::engine::general_purpose::STANDARD.encode(bytes.into_inner());
    pictures.0.insert(
        path.clone(),
        json!({
            "name": name, "mimeType": "image/png", "data": data, "done": true,
        }),
    );
    Ok(Picture {
        path,
        name: name.into(),
    })
}

#[tokio::test]
async fn fixture_serves_only_the_pictures_it_generated() {
    let mut pictures = Pictures::default();
    let known = picture(&mut pictures, "test.png", RgbaImage::new(1, 1)).unwrap();
    let client = halterio_rpc::memory_client(Arc::new(pictures));
    let read = |path: &str| client.call(methods::READ_ATTACHMENT_CHUNK, json!({ "path": path }));
    let chunk = read(&known.path).await.unwrap();
    assert_eq!(chunk["name"], known.name);
    assert_eq!(chunk["done"], true);
    assert!(read("/outside/the/fixture.png").await.is_err());
    assert!(
        client
            .call(methods::LIST_AGENT_ACCOUNTS, json!({}))
            .await
            .is_err()
    );
}

fn choices(pictures: &mut Pictures) -> anyhow::Result<Dialog> {
    let mut option = |label: &str, description: &str, name: &str, image, suggested| {
        anyhow::Ok(Choice {
            label: label.into(),
            description: Some(description.into()),
            picture: Some(picture(pictures, name, image)?),
            suggested,
        })
    };
    Ok(Dialog {
        title: "Which checkout button?".into(),
        blocks: vec![
            Block::Text {
                text: "The new checkout is ready except for its button. Both pass the \
                       **contrast** check, and `CheckoutButton.tsx` is the only file that changes."
                    .into(),
            },
            Block::Choice {
                id: String::new(),
                label: "Button".into(),
                options: vec![
                    option(
                        "Green, full width",
                        "Matches the cart. Easy to reach on a phone.",
                        "green.png",
                        mockup(960, 600, [34, 160, 94, 255], false, true),
                        true,
                    )?,
                    option(
                        "Blue, on the right",
                        "Matches the rest of the site.",
                        "blue.png",
                        mockup(960, 600, [52, 104, 232, 255], true, false),
                        false,
                    )?,
                ],
                multiple: false,
                optional: false,
            },
            Block::Choice {
                id: String::new(),
                label: "Where should it show first?".into(),
                options: vec![
                    Choice {
                        label: "Web".into(),
                        ..Default::default()
                    },
                    Choice {
                        label: "Phones".into(),
                        description: Some("Needs a new release of the app.".into()),
                        ..Default::default()
                    },
                ],
                multiple: true,
                optional: true,
            },
            Block::Input {
                id: String::new(),
                label: "What should it say?".into(),
                placeholder: None,
                value: Some("Pay now".into()),
                multiline: false,
                optional: true,
            },
        ],
        approval: false,
    })
}

fn approval(pictures: &mut Pictures) -> anyhow::Result<Dialog> {
    Ok(Dialog {
        title: "Ship the new empty cart?".into(),
        blocks: vec![
            Block::Text {
                text: "What changes for customers:\n\n- An empty cart suggests three products\n\
                       - The old “Nothing here” page goes away\n\nNothing changes for a cart with \
                       items in it."
                    .into(),
            },
            Block::Image {
                picture: picture(
                    pictures,
                    "empty-cart.png",
                    mockup(1440, 810, [34, 160, 94, 255], true, true),
                )?,
                caption: Some("The new page on a laptop".into()),
            },
        ],
        approval: true,
    })
}

/// As long as a dialog gets: eight questions.
fn long() -> Dialog {
    let choice = |label: &str, options: &[&str]| Block::Choice {
        id: String::new(),
        label: label.into(),
        options: options
            .iter()
            .map(|label| Choice {
                label: (*label).into(),
                ..Default::default()
            })
            .collect(),
        multiple: false,
        optional: false,
    };
    let input = |label: &str, multiline| Block::Input {
        id: String::new(),
        label: label.into(),
        placeholder: None,
        value: None,
        multiline,
        optional: false,
    };
    Dialog {
        title: "Before I set up the shop".into(),
        blocks: vec![
            choice("Where do you sell?", &["Only here", "Europe", "Everywhere"]),
            choice("Who pays for shipping?", &["The customer", "The shop"]),
            input("What is the shop called?", false),
            choice("Which payments?", &["Cards", "Cards and PayPal"]),
            input("What should the welcome email say?", true),
            choice("May people order without an account?", &["Yes", "No"]),
            choice("How long can they return things?", &["14 days", "30 days"]),
            input("Who gets the order emails?", false),
        ],
        approval: false,
    }
}

fn words() -> Dialog {
    Dialog {
        title: "What should the release be called?".into(),
        blocks: vec![Block::Choice {
            id: String::new(),
            label: "Name".into(),
            options: ["Beetle", "Moth", "Ladybird"]
                .map(|label| Choice {
                    label: label.into(),
                    ..Default::default()
                })
                .into(),
            multiple: false,
            optional: false,
        }],
        approval: false,
    }
}

fn said(id: &str, role: &str, text: &str, at: i64, device: &str) -> SessionMessageEntry {
    serde_json::from_value(json!({
        "id": id, "role": role, "createdAt": at, "deviceId": device, "status": "complete",
        "parts": [{ "id": "t", "kind": "text", "text": text }],
    }))
    .unwrap()
}

fn argument(name: &str) -> Option<String> {
    let mut args = std::env::args();
    args.find(|arg| arg == name)?;
    args.next()
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let name = argument("--state").unwrap_or_else(|| "choices".into());
    let side = |flag, or| argument(flag).and_then(|v| v.parse().ok()).unwrap_or(or);
    let (width, height) = (side("--width", 1200.0_f32), side("--height", 900.0_f32));
    let temp = tempfile::tempdir()?;
    let mut pictures = Pictures::default();

    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    let device = "local".to_owned();
    let data = temp.path().join("ui");
    std::fs::create_dir(&data)?;
    let boot = EngineBootConfig {
        data_dir: data.clone(),
        ipc_port: 0,
        edge_url: String::new(),
        edge_token: None,
        org_id: None,
        workos_client_id: None,
        default_harness: halterio_proto::HarnessId::ClaudeCode,
    };
    let chats = vec![serde_json::from_value(json!({
        "id": CHAT, "deviceId": device, "title": "Checkout", "archived": false,
        "createdAt": Utc::now(), "config": { "harness": "claude-code", "sandbox": "workspace-write" },
    }))?];

    let start = (Utc::now() - TimeDelta::hours(2)).timestamp_millis();
    let at = |minutes: i64| start + minutes * 60_000;
    let ask = |id: &str, dialog: Dialog, minutes: i64| {
        dialog_entry(
            id,
            dialog.validate().expect("a valid dialog"),
            at(minutes),
            &device,
        )
    };
    let transcript = vec![
        said("u1", "user", "Finish the new checkout", at(0), &device),
        said(
            "a1",
            "assistant",
            "First, a name for the release.",
            at(1),
            &device,
        ),
        ask("named", words(), 2),
        done_entry(
            "named",
            DialogOutcome::Answered,
            Some(Response {
                answers: vec![Answer {
                    id: "q1".into(),
                    picks: vec![],
                    text: "Dragonfly".into(),
                }],
                ..Default::default()
            }),
            at(20),
            &device,
        ),
        said("u2", "user", "Name: Dragonfly", at(20), &device),
        said(
            "a2",
            "assistant",
            "Dragonfly it is. I asked you about the button and the empty cart; I’ll go on once you \
             answer.",
            at(40),
            &device,
        ),
        ask("choices", choices(&mut pictures)?, 41),
        ask("approval", approval(&mut pictures)?, 42),
        ask("long", long(), 43),
    ];
    let handle =
        state::EngineHandle::from_test_client(halterio_rpc::memory_client(Arc::new(pictures)));
    let mut session: halterio_proto::Session = serde_json::from_value(json!({
        "chatId": CHAT, "deviceId": device, "status": "idle", "updatedAt": Utc::now(),
    }))?;
    session.open_dialogs = [
        ("choices", "Which checkout button?"),
        ("approval", "Ship the new empty cart?"),
        ("long", "Before I set up the shop"),
    ]
    .map(|(id, title)| OpenDialog {
        id: id.into(),
        title: title.into(),
        at: Utc::now(),
    })
    .into();
    let bug = json!({
        "sessionId": CHAT, "species": "ladybird", "createdAt": Utc::now(),
    });

    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
            gpui_tokio::init(cx);
            halterio_editor::init(cx);
            let settings = interaction_fixture::settings();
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
            terminal::panel::init(cx);
            app_menus::init(cx);
            let state = cx.new(|_| {
                let mut s = state::AppState::new();
                s.fixture_attachment_engine(handle);
                s.connection = halterio_proto::view::ConnectionStatus::Ready;
                s.workspace_scope = Some(halterio_proto::WorkspaceScope::Development);
                s.local_device_id = Some(device.clone());
                s.devices = vec![
                    serde_json::from_value(json!({"id": device, "name": "This device",
                    "platform": std::env::consts::OS, "lastSeenAt": null}))
                    .unwrap(),
                ];
                s.chats = chats;
                s.sessions = vec![session];
                s.sidebar_preferences.hive = vec![serde_json::from_value(bug).unwrap()];
                s.selected_chat = Some(CHAT.into());
                s.auto_selected = true;
                s.chats_synced = true;
                s.spaces_synced = true;
                s.no_project = true;
                s
            });
            let window = cx
                .open_window(
                    WindowOptions {
                        // Looked at from outside: it never takes the keyboard.
                        focus: false,
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            interaction_fixture::viewport(width, height),
                        ))),
                        ..Default::default()
                    },
                    |window, cx| {
                        window.set_rem_size(px(typography::font_size(cx).pixels()));
                        cx.new(|cx| shell::Shell::new(state.clone(), boot, cx))
                    },
                )
                .expect("open the agent dialog fixture");
            interaction_fixture::capture(window.into(), &format!("dialog-{name}"), 2300, cx);
            cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(800))
                    .await;
                state.update(cx, |s, cx| {
                    s.receive_transcript_frame(
                        halterio_doc::TranscriptFrame::Reset { reset: transcript },
                        cx,
                    )
                    .unwrap();
                    cx.notify();
                });
                let (id, changing) = match name.as_str() {
                    "chat" => return,
                    "approval" => ("approval", false),
                    "changes" => ("approval", true),
                    "answered" => ("named", false),
                    "long" | "missed" => ("long", false),
                    _ => ("choices", false),
                };
                window
                    .update(cx, |shell, window, cx| {
                        shell.fixture_open_dialog(id, changing, cx);
                        if name == "enlarged" {
                            shell.fixture_enlarge_picture(window, cx);
                        }
                    })
                    .ok();
                if name == "missed" {
                    // Once it was laid out.
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(500))
                        .await;
                    window
                        .update(cx, |shell, _, cx| shell.fixture_submit_dialog(cx))
                        .ok();
                }
            })
            .detach();
        });
    drop(runtime);
    Ok(())
}
