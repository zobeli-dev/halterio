//! Continue on another computer (DAN-130): the production Shell on made-up
//! sessions and computers. An in-process engine with a folder of its own is
//! there for the composer; the dialog doesn't ask it anything.
//!
//! It captures the session menu's row, the dialog (checking, no computer,
//! picking, one of the account, one that is only paired, continuing, and a
//! refusal with each kind of button), and the links on both sides: the line
//! above the original's composer and the seam in the new session, each with
//! its row on the session card, and both without the other session in this
//! app. Last the dialog with all it can say in the smallest window.
//!
//! `HALTERIO_PALETTE_LIGHT` shows the light appearance. `--capture <dir>`
//! saves `<name>-<dark|light>.png` there (outside the checkout) and quits.
//! `--only <name>` shows one state and, without `--capture`, stays on it.
//!
//! `cargo run -p halterio-ui --example continue-chat-fixture --features ui-fixture -- --capture /tmp/continue`
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chrono::{TimeDelta, Utc};
use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
use halterio_doc::{
    ContinuedOrigin, ForkKind, ForkResume, ForkSeam, MessagePart, MessageRole, MessageStatus,
    SessionMessageEntry,
};
use halterio_proto::Chat;
use halterio_proto::chat_continuation::{ContinuationPlan, ContinuationRefusal, PushBy};
use halterio_ui::*;
use serde_json::json;

const HERE: &str = "mini";
const ORIGINAL: &str = "original";
const CONTINUED: &str = "continued";

fn argument(name: &str) -> Option<String> {
    let mut args = std::env::args();
    args.find(|arg| arg == name)?;
    args.next()
}

fn port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn devices(others: bool) -> Vec<halterio_proto::Device> {
    let now = Utc::now();
    let mut devices = vec![json!({
        "id": HERE, "name": "Mac mini", "platform": "macos", "lastSeenAt": now,
    })];
    if others {
        devices.extend([
            json!({ "id": "studio", "name": "Studio", "platform": "macos", "lastSeenAt": now,
                "capabilities": ["direct-link-host"] }),
            json!({ "id": "laptop", "name": "MacBook Pro", "platform": "macos", "lastSeenAt": now }),
            json!({ "id": "tower", "name": "Office tower", "platform": "windows",
                "lastSeenAt": now - TimeDelta::days(3) }),
        ]);
    }
    serde_json::from_value(json!(devices)).unwrap()
}

fn link(chat_id: &str, device: &str, name: &str, title: &str) -> serde_json::Value {
    json!({ "chatId": chat_id, "deviceId": device, "deviceName": name, "title": title,
        "at": Utc::now() })
}

fn original() -> Chat {
    serde_json::from_value(json!({
        "id": ORIGINAL, "deviceId": HERE, "spaceId": "portal", "title": "Fix the login redirect", "archived": false,
        "createdAt": Utc::now() - TimeDelta::hours(3), "lastMessageAt": Utc::now(),
        "config": { "harness": "codex", "model": null, "reasoning": null,
            "sandbox": "danger-full-access" },
        "continuedTo": link(CONTINUED, "studio", "Studio", "Fix the login redirect (continued)"),
    }))
    .unwrap()
}

fn continued() -> Chat {
    serde_json::from_value(json!({
        "id": CONTINUED, "deviceId": "studio", "spaceId": "portal-studio", "title": "Fix the login redirect (continued)",
        "archived": false, "createdAt": Utc::now() - TimeDelta::hours(1),
        "config": { "harness": "codex", "model": null, "reasoning": null,
            "sandbox": "danger-full-access" },
        "continuedFrom": link(ORIGINAL, HERE, "Mac mini", "Fix the login redirect"),
    }))
    .unwrap()
}

fn entry(id: &str, role: MessageRole, parts: Vec<MessagePart>) -> SessionMessageEntry {
    SessionMessageEntry {
        id: id.into(),
        role,
        parts,
        created_at: (Utc::now() - TimeDelta::minutes(40)).timestamp_millis(),
        device_id: HERE.into(),
        status: Some(MessageStatus::Complete),
        continuation_of: None,
        duration_ms: None,
    }
}

fn history() -> Vec<SessionMessageEntry> {
    let text = |id: &str, role, text: &str| {
        let part = MessagePart::Text {
            id: "t0".into(),
            text: text.into(),
        };
        entry(id, role, vec![part])
    };
    vec![
        text(
            "u1",
            MessageRole::User,
            "After signing in, people land on the home page instead of the page they asked for.",
        ),
        text(
            "a1",
            MessageRole::Assistant,
            "The sign-in form drops the `next` parameter when it posts. I kept it in a hidden \
             field and pushed the fix to `fix-login`. The tests pass.",
        ),
    ]
}

fn seam() -> SessionMessageEntry {
    let seam = MessagePart::Fork {
        id: format!("fork:{CONTINUED}"),
        source_chat_id: ORIGINAL.into(),
        source_title: "Fix the login redirect".into(),
        seam: Some(ForkSeam {
            kind: ForkKind::Continued,
            message_id: None,
            resume: ForkResume::Summary,
            harness: Some("codex".into()),
            origin: Some(ContinuedOrigin {
                device_id: HERE.into(),
                device_name: "Mac mini".into(),
                root: "/work/portal".into(),
                cwd: "/work/portal".into(),
                branch: Some("fix-login".into()),
                commit: "a1b2c3d4e5f6".into(),
                omitted: 12,
            }),
            note: None,
        }),
    };
    entry("fork", MessageRole::System, vec![seam])
}

fn plan(extras: bool) -> ContinuationPlan {
    let mut plan = json!({
        "chatId": ORIGINAL, "deviceId": HERE, "deviceName": "Mac mini",
        "title": "Fix the login redirect",
        "config": { "harness": "codex", "model": null, "reasoning": null,
            "sandbox": "danger-full-access" },
        "root": "/work/portal", "cwd": "/work/portal", "subfolder": "",
        "branch": "fix-login", "commit": "a1b2c3d4e5f6",
        "originUrl": "https://github.com/acme/portal.git",
    });
    if extras {
        plan["pullRequest"] = 42.into();
        plan["submodules"] = true.into();
        plan["hiddenEdits"] = 2.into();
    }
    serde_json::from_value(plan).unwrap()
}

/// One state of the dialog: with a plan or not, and what was picked.
struct Dialog {
    name: &'static str,
    plan: Option<bool>,
    picked: Option<&'static str>,
    refusal: Option<ContinuationRefusal>,
    continuing: bool,
}

fn dialogs() -> Vec<Dialog> {
    let dialog = |name, plan, picked| Dialog {
        name,
        plan,
        picked,
        refusal: None,
        continuing: false,
    };
    let source = |name, refusal| Dialog {
        refusal: Some(refusal),
        ..dialog(name, None, None)
    };
    let target = |name, refusal| Dialog {
        refusal: Some(refusal),
        ..dialog(name, Some(false), Some("studio"))
    };
    vec![
        dialog("checking", None, None),
        dialog("picking", Some(false), None),
        dialog("picked", Some(true), Some("laptop")),
        dialog("paired", Some(false), Some("studio")),
        Dialog {
            continuing: true,
            ..dialog("continuing", Some(false), Some("laptop"))
        },
        source(
            "refused-push",
            ContinuationRefusal::uncommitted(4, PushBy::Agent),
        ),
        source(
            "refused-person",
            ContinuationRefusal::uncommitted(4, PushBy::Person),
        ),
        source("refused-stop", ContinuationRefusal::working()),
        source(
            "refused-again",
            ContinuationRefusal::source_offline("Mac mini"),
        ),
        target(
            "refused-sign-in",
            ContinuationRefusal::agent_signed_out(halterio_proto::HarnessId::Codex, "Studio"),
        ),
        target(
            "refused-unfinished",
            ContinuationRefusal::unfinished("Studio"),
        ),
    ]
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let light = std::env::var_os("HALTERIO_PALETTE_LIGHT").is_some();
    let only = argument("--only");
    let capture = argument("--capture").map(std::path::PathBuf::from);
    if let Some(dir) = &capture {
        std::fs::create_dir_all(dir)?;
        let dir = dir.canonicalize()?;
        let repository = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()?;
        anyhow::ensure!(
            !dir.starts_with(&repository),
            "Captures must stay outside the repository"
        );
    }
    let temp = tempfile::tempdir()?;
    let core = Arc::new(runtime.block_on(async {
        halterio_engine::EngineCore::assemble(
            &temp.path().join("engine"),
            Arc::new(halterio_engine::default_registry()),
            halterio_proto::HarnessId::Codex,
            None,
        )
    })?);
    let project = temp.path().join("portal");
    std::fs::create_dir(&project)?;
    core.workspace.create_space(
        "portal",
        &core.device_id,
        &project.to_string_lossy(),
        Some("portal".into()),
        false,
    )?;
    let ipc_port = port();
    let data = temp.path().join("ui");
    std::fs::create_dir(&data)?;
    let _ipc = runtime.block_on(halterio_engine::serve_ipc(
        ipc_port,
        &data,
        core.rpc_service(),
    ))?;
    let boot = EngineBootConfig {
        data_dir: data.clone(),
        ipc_port,
        edge_url: String::new(),
        edge_token: None,
        org_id: None,
        workos_client_id: None,
        default_harness: halterio_proto::HarnessId::Codex,
    };
    let handle = runtime.block_on(state::EngineHandle::bootstrap(boot.clone()))?;

    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
            gpui_tokio::init(cx);
            halterio_editor::init(cx);
            let mut settings = settings::UiSettings::default();
            settings.sidebar_width = 260.0;
            settings.session_info_hidden = false;
            settings.surface = halterio_theme::SurfacePreference::Opaque;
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
                if light {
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
                s.local_device_id = Some(HERE.into());
                s.devices = devices(true);
                s.set_cloud_computers(
                    &serde_json::from_value(json!({ "computers": [{
                        "id": "cc-1", "name": "Cloud computer", "state": "stopped",
                        "machine": "default", "createdAt": 0, "deviceId": "cloud-box",
                    }] }))
                    .unwrap(),
                );
                s.chats = vec![original(), continued()];
                s.spaces = serde_json::from_value(json!([
                    { "id": "portal", "deviceId": HERE, "path": "/work/portal",
                      "name": "portal", "createdAt": Utc::now() },
                    { "id": "portal-studio", "deviceId": "studio", "path": "/work/portal",
                      "name": "portal", "createdAt": Utc::now() },
                ]))
                .unwrap();
                s.selected_space = Some("portal".into());
                s.transcript = history();
                s.transcript_replayed = true;
                s.selected_chat = Some(ORIGINAL.into());
                s.auto_selected = true;
                s.chats_synced = true;
                s.spaces_synced = true;
                s
            });
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(20.), px(40.)),
                            size(px(1400.), px(820.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| cx.new(|cx| shell::Shell::new(state.clone(), boot, cx)),
                )
                .unwrap();
            cx.activate(true);
            let capturing = capture.is_some();
            if !capturing {
                cx.on_window_closed(|cx, _| cx.quit()).detach();
            }
            let tone = if light { "light" } else { "dark" };
            cx.spawn(async move |cx| {
                let executor = cx.background_executor().clone();
                let wait = |ms: u64| executor.timer(Duration::from_millis(ms));
                let any: gpui::AnyWindowHandle = window.into();
                let shot = |name: &str, cx: &mut gpui::AsyncApp| {
                    let Some(dir) = capture.clone() else {
                        return;
                    };
                    let file = dir.join(format!("{name}-{tone}.png"));
                    let saved = any
                        .update(cx, |_, w, cx| {
                            w.draw(cx).clear();
                            w.render_to_image()
                                .ok()
                                .is_some_and(|image| image.save(&file).is_ok())
                        })
                        .unwrap_or(false);
                    if saved {
                        println!("saved {}", file.display());
                    } else {
                        eprintln!("couldn’t save {}", file.display());
                    }
                };
                let shell = any
                    .update(cx, |root, _, _| root.downcast::<shell::Shell>().ok())
                    .ok()
                    .flatten()
                    .expect("the shell");
                let wanted = |name: &str| only.as_deref().is_none_or(|only| only == name);
                wait(2500).await;

                if wanted("menu") {
                    shell.update(cx, |shell, cx| {
                        shell.fixture_continue_chat_menu(ORIGINAL, cx);
                    });
                    wait(800).await;
                    shot("menu", cx);
                }
                for dialog in dialogs() {
                    if !wanted(dialog.name) {
                        continue;
                    }
                    shell.update(cx, |shell, cx| {
                        shell.fixture_close_continue_chat(cx);
                        shell.fixture_continue_chat(
                            ORIGINAL,
                            dialog.plan.map(plan),
                            dialog.picked,
                            dialog.refusal.clone(),
                            dialog.continuing,
                            cx,
                        );
                    });
                    wait(800).await;
                    shot(dialog.name, cx);
                }
                if wanted("no-computer") {
                    state.update(cx, |state, cx| {
                        state.devices = devices(false);
                        state.set_cloud_computers(&Default::default());
                        cx.notify();
                    });
                    shell.update(cx, |shell, cx| {
                        let plan = Some(plan(false));
                        shell.fixture_continue_chat(ORIGINAL, plan, None, None, false, cx);
                    });
                    wait(800).await;
                    shot("no-computer", cx);
                    state.update(cx, |state, cx| {
                        state.devices = devices(true);
                        cx.notify();
                    });
                }

                // The links, with and without the session at the other end.
                for (name, here, both) in [
                    ("link-original", ORIGINAL, true),
                    ("link-original-unknown", ORIGINAL, false),
                    ("link-new", CONTINUED, true),
                    ("link-new-unknown", CONTINUED, false),
                ] {
                    if !wanted(name) {
                        continue;
                    }
                    shell.update(cx, |shell, cx| shell.fixture_close_continue_chat(cx));
                    state.update(cx, |state, cx| {
                        state.chats = vec![original(), continued()];
                        state.chats.retain(|chat| both || chat.id == here);
                        state.selected_chat = Some(here.into());
                        state.transcript = history();
                        if here == CONTINUED {
                            state.transcript.push(seam());
                        }
                        state.transcript_replayed = true;
                        cx.notify();
                    });
                    wait(1500).await;
                    shot(name, cx);
                }

                if wanted("low-window") {
                    let _ = any.update(cx, |_, window, _| window.resize(size(px(640.), px(480.))));
                    state.update(cx, |state, cx| {
                        state.chats = vec![original(), continued()];
                        cx.notify();
                    });
                    shell.update(cx, |shell, cx| {
                        let plan = Some(plan(true));
                        shell.fixture_continue_chat(
                            ORIGINAL,
                            plan,
                            Some("studio"),
                            None,
                            false,
                            cx,
                        );
                    });
                    wait(1500).await;
                    shot("low-window", cx);
                }

                if capturing {
                    let _ = any.update(cx, |_, window, _| window.remove_window());
                    wait(500).await;
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });
    runtime.block_on(core.shutdown());
    Ok(())
}
