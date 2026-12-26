//! The landing page's product shot: a busy, believable Halterio window.
//!
//! The real shell with synthetic data and no engine: five projects on two
//! computers, sessions in every attention group (pinned, Needs you, Running,
//! Recent, Settled) on several harnesses, pull requests on their rows, side
//! chats a lead agent started, and the open session's transcript (reads,
//! searches, edits, commands, an MCP call that starts helpers) beside the
//! Design pane rendering the page that session wrote.
//!
//!   landing-shot-fixture [out-dir]            # default /tmp/halterio-landing-shot
//!
//! Writes `landing-shot-dark.png` (or `-light` with HALTERIO_PALETTE_LIGHT).
//! HALTERIO_FIXTURE_SIZE=WxH sizes the window (default 1440x900, the
//! landing's 1.6 ratio). macOS only: it captures with `screencapture`.
use gpui::{AppContext, AsyncApp, Bounds, WindowBounds, WindowOptions, px, size};
use halterio_ui::design::{BridgeMessage, DesignEvent};
use halterio_ui::*;
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

async fn pause(cx: &mut AsyncApp, ms: u64) {
    cx.background_executor().timer(Duration::from_millis(ms)).await;
}

/// Draw and present a frame now: a window started from a terminal may get no
/// display-link frames, and the design page is placed when a frame presents.
fn present(window: gpui::WindowHandle<shell::Shell>, cx: &mut AsyncApp) {
    let _ = gpui::AnyWindowHandle::from(window).update(cx, |_, w, cx| {
        w.refresh();
        let arena = w.draw(cx);
        w.present_if_needed();
        arena.clear();
    });
}

#[cfg(target_os = "macos")]
fn capture(path: &Path) -> anyhow::Result<()> {
    let app = objc2_app_kit::NSApplication::sharedApplication(objc2::MainThreadMarker::new().unwrap());
    let window = app
        .keyWindow()
        .or_else(|| app.mainWindow())
        .or_else(|| app.windows().iter().find(|window| window.isVisible()))
        .ok_or_else(|| anyhow::anyhow!("fixture window is not available"))?;
    let status = std::process::Command::new("/usr/sbin/screencapture")
        .args(["-x", "-o", "-l", &window.windowNumber().to_string()])
        .arg(path)
        .status()?;
    anyhow::ensure!(status.success(), "screenshot capture failed");
    eprintln!("captured {}", path.display());
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn capture(_: &Path) -> anyhow::Result<()> {
    anyhow::bail!("the landing shot is captured on macOS")
}

fn bring_to_front() {
    #[cfg(target_os = "macos")]
    {
        let app = objc2_app_kit::NSApplication::sharedApplication(objc2::MainThreadMarker::new().unwrap());
        for window in app.windows().iter() {
            window.orderFrontRegardless();
        }
    }
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// One session in the sidebar.
struct Row {
    id: &'static str,
    space: &'static str,
    title: &'static str,
    branch: &'static str,
    harness: &'static str,
    model: &'static str,
    /// Minutes since it was created.
    age: i64,
    /// working | awaitingInput | errored; `None` when idle.
    status: Option<&'static str>,
    /// Finished and not seen yet: a Done in Needs you.
    unseen: bool,
    pr: Option<u64>,
    archived: bool,
}

const ROWS: &[Row] = &[
    Row { id: "landing", space: "fieldnotes", title: "Design the Fieldnotes landing page", branch: "fieldnotes/landing-page", harness: "claude-code", model: "claude-opus-5-5", age: 9, status: None, unseen: false, pr: Some(418), archived: false },
    Row { id: "palette", space: "fieldnotes", title: "Polish the command palette", branch: "fieldnotes/command-palette", harness: "claude-code", model: "claude-opus-5-5", age: 25, status: None, unseen: false, pr: Some(413), archived: false },
    Row { id: "auth", space: "api", title: "Fix auth token refresh", branch: "api/token-refresh", harness: "codex", model: "gpt-5.5-codex", age: 41, status: None, unseen: false, pr: Some(214), archived: false },
    Row { id: "ratelimit", space: "api", title: "Rate limiter for /v2", branch: "api/rate-limit", harness: "devin", model: "devin-2", age: 14, status: Some("awaitingInput"), unseen: false, pr: None, archived: false },
    Row { id: "review", space: "fieldnotes", title: "Review pull request comments", branch: "fieldnotes/review-comments", harness: "codex", model: "gpt-5.5-codex", age: 33, status: None, unseen: true, pr: Some(416), archived: false },
    Row { id: "webhooks", space: "api", title: "Retry idempotent webhooks", branch: "api/retry-webhooks", harness: "codex", model: "gpt-5.5-codex", age: 6, status: Some("working"), unseen: false, pr: None, archived: false },
    Row { id: "haptics", space: "ios", title: "Haptics on the approval sheet", branch: "ios/approval-haptics", harness: "cursor", model: "composer-2", age: 11, status: Some("working"), unseen: false, pr: None, archived: false },
    Row { id: "contrast", space: "ledger", title: "Audit contrast on the light theme", branch: "ledger/light-contrast", harness: "pi", model: "pi-coder", age: 18, status: Some("working"), unseen: false, pr: None, archived: false },
    Row { id: "billing", space: "ledger", title: "Billing screens", branch: "ledger/billing-screens", harness: "claude-code", model: "claude-opus-5-5", age: 95, status: None, unseen: false, pr: Some(219), archived: false },
    Row { id: "codegen", space: "docs", title: "OpenAPI client codegen", branch: "docs/openapi-codegen", harness: "grok", model: "grok-code-2", age: 140, status: None, unseen: false, pr: None, archived: false },
    Row { id: "quickstart", space: "docs", title: "Rewrite the quickstart", branch: "docs/quickstart", harness: "opencode", model: "opencode-pro", age: 190, status: None, unseen: false, pr: Some(208), archived: false },
    Row { id: "sync-audit", space: "fieldnotes", title: "Audit chat sync", branch: "fieldnotes/audit-sync", harness: "claude-code", model: "claude-opus-5-5", age: 400, status: None, unseen: false, pr: Some(402), archived: true },
    Row { id: "onboarding", space: "ios", title: "Onboarding copy pass", branch: "ios/onboarding-copy", harness: "hermes", model: "hermes-4", age: 600, status: None, unseen: false, pr: Some(97), archived: true },
];

/// Helpers the open session's lead started, each in its own worktree.
const SIDE: &[(&str, &str, &str, &str, Option<&str>, bool)] = &[
    ("side-mobile", "Mobile pass on the landing page", "fieldnotes/landing-mobile", "cursor", Some("working"), false),
    ("side-copy", "Tighten the hero copy", "fieldnotes/landing-copy", "codex", None, true),
];

fn transcript() -> serde_json::Value {
    let t = 1_794_000_000_000_i64;
    let tool = |id: &str, call: serde_json::Value, output: &str| json!({"id":id,"kind":"tool","call":call,"resolved":true,"output":output});
    json!([
        {"id":"u1","role":"user","createdAt":t,"deviceId":"local","parts":[{"id":"t","kind":"text","text":"Design a calm landing page for Fieldnotes: warm neutrals, a serif headline, and spacing I can tweak. Have a helper do the mobile pass while you work on the desktop layout."}]},
        {"id":"a1","role":"assistant","createdAt":t+1000,"deviceId":"local","status":"complete","parts":[
            {"id":"r","kind":"reasoning","text":"Read the design system first, then the existing marketing copy."},
            tool("t1", json!({"kind":"readFile","path":"designs/design-system.md"}), "142 lines"),
            tool("t2", json!({"kind":"search","pattern":"--accent|--paper","path":"designs"}), "6 matches in 2 files"),
            tool("t3", json!({"kind":"readFile","path":"src/marketing/copy.ts"}), "88 lines"),
            {"id":"x1","kind":"text","text":"The design system already has the project’s green and a warm paper tone, so I’ll build on those. Starting a helper for the mobile pass in its own worktree."},
            tool("t4", json!({"kind":"mcp","server":"halterio","tool":"create_chats","input":{"chats":[{"harness":"cursor","title":"Mobile pass on the landing page","worktree":true},{"harness":"codex","title":"Tighten the hero copy","worktree":true}]}}), "2 chats created"),
            tool("t5", json!({"kind":"writeFile","path":"designs/landing.html"}), "Wrote 212 lines"),
            tool("t6", json!({"kind":"editFile","path":"designs/design-system.md"}), "Updated"),
            tool("t7", json!({"kind":"exec","command":"pnpm lint:designs"}), "✓ 4 designs, 0 problems"),
            {"id":"x2","kind":"text","text":"The first version is in `designs/landing.html`, open in the Design pane.\n\n- A New York headline on warm paper, with the project’s green for actions and an amber highlight.\n- Three feature cards and a notes preview, so the page shows the product instead of describing it.\n- `--radius`, `--gap`, `--accent` and `--highlight` are `@tweak` variables: drag them in the pane and I’ll keep what you pick.\n\nThe mobile pass is running in its own worktree, and the hero copy helper is done. Want me to open a pull request once the mobile pass lands?"}
        ]},
        {"id":"u2","role":"user","createdAt":t+60_000,"deviceId":"local","parts":[{"id":"t","kind":"text","text":"Yes. Merge the copy helper’s branch first, then open the PR against main."}]},
        {"id":"a2","role":"assistant","createdAt":t+61_000,"deviceId":"local","status":"complete","parts":[
            tool("t8", json!({"kind":"mcp","server":"halterio","tool":"wait_for_chats","input":{"until":"any"}}), "Tighten the hero copy: done, +12 −9, fieldnotes/landing-copy"),
            tool("t9", json!({"kind":"exec","command":"git merge --no-ff fieldnotes/landing-copy"}), "Merge made by the 'ort' strategy. 2 files changed"),
            tool("t10", json!({"kind":"exec","command":"gh pr create --base main --title \"Landing page design\""}), "https://github.com/fieldnotes/fieldnotes/pull/418"),
            {"id":"x3","kind":"text","text":"Merged the copy changes and opened **#418, Landing page design**. The mobile pass will push to the same branch when it finishes, and I’ll tell you if it needs a decision."}
        ]}
    ])
}

struct Seen {
    loads: usize,
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter(std::env::var("RUST_LOG").unwrap_or_else(|_| "warn".into())).init();
    let output = PathBuf::from(std::env::args().nth(1).unwrap_or_else(|| "/tmp/halterio-landing-shot".into()));
    std::fs::create_dir_all(&output)?;
    let (width, height) = std::env::var("HALTERIO_FIXTURE_SIZE")
        .ok()
        .and_then(|v| v.split_once('x').and_then(|(w, h)| Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?))))
        .unwrap_or((1440.0, 900.0));
    let temp = tempfile::tempdir()?;
    let data = temp.path().join("data");
    let checkout = temp.path().join("fieldnotes");
    copy_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/design-fixture"), &checkout)?;
    let failure = Arc::new(Mutex::new(None::<String>));
    let result = failure.clone();
    gpui_platform::application().with_assets(icons::Assets).run(move |cx| {
        gpui_tokio::init(cx);
        halterio_editor::init(cx);
        let mut settings = settings::UiSettings::default();
        settings.sidebar_show_branch = true;
        // Attention groups: Needs you, Running, Recent, the inbox the page talks about.
        settings.sidebar_organization = settings::SidebarOrganization::ByAttention;
        settings.sidebar_width = 300.0;
        settings.sidebar_pins_mut("local".into()).extend(["landing".into(), "palette".into()]);
        settings.surface = halterio_theme::SurfacePreference::Frosted;
        settings.save(&data).unwrap();
        settings::init(settings.clone(), data.clone(), cx);
        let fonts = typography::register_fonts(cx);
        typography::init(settings.ui_font_family.clone(), settings.ui_font_size, settings.terminal_font_family.clone(), settings.terminal_font_size, settings.code_font_family.clone(), settings.code_font_size, fonts, cx);
        theme_library::init(data.clone(), cx);
        let light = std::env::var_os("HALTERIO_PALETTE_LIGHT").is_some();
        appearance::init(if light { appearance::AppearanceMode::Light } else { appearance::AppearanceMode::Dark }, settings.theme_selection, settings.accent, settings.surface, cx);
        history::init(settings.git_history_columns, settings.git_history_column_widths, settings.git_history_column_order, settings.git_history_author_display, cx);
        composer::init(cx, settings.composer_send_behavior);
        terminal::panel::init(cx);
        app_menus::init(cx);
        let path = checkout.to_string_lossy().to_string();
        let state = cx.new(|_| {
            let now = chrono::Utc::now();
            let mut s = state::AppState::new();
            s.connection = halterio_proto::view::ConnectionStatus::Ready;
            s.workspace_scope = Some(halterio_proto::WorkspaceScope::Local);
            s.local_device_id = Some("local".into());
            s.devices = vec![
                serde_json::from_value(json!({"id":"local","name":"Studio Mac","platform":"macos","lastSeenAt":null})).unwrap(),
                serde_json::from_value(json!({"id":"remote","name":"Build server","platform":"linux","lastSeenAt":now})).unwrap(),
            ];
            s.selected_chat = Some("landing".into());
            s.selected_space = Some("fieldnotes".into());
            s.auto_selected = true;
            s.chats_synced = true;
            s.spaces_synced = true;
            s.spaces = vec![
                serde_json::from_value(json!({"id":"fieldnotes","deviceId":"local","name":"fieldnotes","path":path,"createdAt":"2026-10-01T00:00:00Z"})).unwrap(),
                serde_json::from_value(json!({"id":"api","deviceId":"remote","name":"API server","path":"/projects/api-server","createdAt":"2026-10-01T00:00:00Z"})).unwrap(),
                serde_json::from_value(json!({"id":"ledger","deviceId":"local","name":"ledger","path":"/Users/demo/code/ledger","createdAt":"2026-10-01T00:00:00Z"})).unwrap(),
                serde_json::from_value(json!({"id":"ios","deviceId":"local","name":"Fieldnotes iOS","path":"/Users/demo/code/fieldnotes-ios","createdAt":"2026-10-01T00:00:00Z"})).unwrap(),
                serde_json::from_value(json!({"id":"docs","deviceId":"remote","name":"docs","path":"/projects/docs","createdAt":"2026-10-01T00:00:00Z"})).unwrap(),
            ];
            let device_of = |space: &str| if matches!(space, "api" | "docs") { "remote" } else { "local" };
            for row in ROWS {
                let device = device_of(row.space);
                let cwd = if row.space == "fieldnotes" { path.clone() } else { format!("/projects/{}", row.space) };
                let mut chat: halterio_proto::Chat = serde_json::from_value(json!({
                    "id":row.id,"deviceId":device,"spaceId":row.space,"cwd":cwd,"title":row.title,"archived":row.archived,
                    "createdAt":now - chrono::Duration::minutes(row.age),
                    "config":{"harness":row.harness,"model":row.model,"reasoning":null,"sandbox":"workspace-write"}
                })).unwrap();
                chat.branch = Some(row.branch.into());
                chat.checkout_id = Some(format!("checkout-{}", row.id));
                chat.source_context = Some(halterio_proto::ConversationSourceContext {
                    checkout_id: format!("checkout-{}", row.id), repo_root: cwd.clone(), cwd: cwd.clone(),
                    branch: row.branch.into(), head_sha: None, observed_at: now,
                });
                let at = now - chrono::Duration::minutes(row.age);
                chat.last_message_at = Some(at);
                chat.last_seen_at = (!row.unseen).then_some(at);
                if let Some(number) = row.pr {
                    s.fixture_sidebar_change_request(halterio_proto::CheckoutChangeRequestStatus {
                        checkout_id: format!("checkout-{}", row.id), device_id: device.into(), cwd: cwd.clone(), branch: row.branch.into(), updated_at: now,
                        change_request: Some(halterio_proto::ChangeRequestSummary {
                            provider: "github".into(), number, title: row.title.into(),
                            url: format!("https://github.com/fieldnotes/{}/pull/{number}", row.space),
                            state: if row.archived { halterio_proto::ChangeRequestState::Merged } else { halterio_proto::ChangeRequestState::Open },
                            base_ref: "main".into(), head_ref: row.branch.into(),
                        }),
                    });
                }
                if let Some(status) = row.status {
                    s.sessions.push(serde_json::from_value(json!({"chatId":row.id,"deviceId":device,"status":status,"startedAt":now,"updatedAt":now})).unwrap());
                }
                s.chats.push(chat);
            }
            let lead = s.chats[0].clone();
            for (ix, (id, title, branch, harness, status, unseen)) in SIDE.iter().enumerate() {
                let mut chat = lead.clone();
                chat.id = (*id).into();
                chat.parent_chat_id = Some(lead.id.clone());
                chat.title = Some((*title).into());
                chat.branch = Some((*branch).into());
                chat.config.as_mut().unwrap().harness = serde_json::from_value(json!(harness)).unwrap();
                chat.source_context = Some(halterio_proto::ConversationSourceContext {
                    checkout_id: format!("{id}-checkout"), repo_root: path.clone(), cwd: format!("/tmp/worktrees/{id}"),
                    branch: (*branch).into(), head_sha: None, observed_at: now,
                });
                chat.created_at = now - chrono::Duration::minutes(7 - ix as i64);
                chat.last_message_at = Some(chat.created_at);
                chat.last_seen_at = (!unseen).then_some(chat.created_at);
                s.chats.push(chat);
                if let Some(status) = status {
                    s.sessions.push(serde_json::from_value(json!({"chatId":id,"deviceId":"local","status":status,"startedAt":now,"updatedAt":now})).unwrap());
                }
            }
            s
        });
        let boot = EngineBootConfig { data_dir: data.clone(), ipc_port: 0, edge_url: String::new(), edge_token: None, org_id: None, workos_client_id: None, default_harness: halterio_proto::HarnessId::ClaudeCode };
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(gpui::point(px(12.), px(30.)), size(px(width), px(height))))),
                    titlebar: Some(gpui::TitlebarOptions { title: None, appears_transparent: true, traffic_light_position: Some(gpui::point(px(14.), px(14.))) }),
                    app_owns_titlebar_drag: true,
                    window_background: theme::Theme::of(cx).window_background_appearance(),
                    ..Default::default()
                },
                |_, cx| {
                    cx.new(|cx| {
                        let mut shell = shell::Shell::new(state.clone(), boot, cx);
                        // The shot shows every attention group, Settled included.
                        shell.fixture_open_settled(cx);
                        shell
                    })
                },
            )
            .unwrap();
        appearance::reapply_window_background(cx);
        state.update(cx, |_, cx| cx.notify());
        cx.activate(true);
        let seen = Arc::new(Mutex::new(Seen { loads: 0 }));
        cx.spawn(async move |cx| loop {
            pause(cx, 40).await;
            present(window, cx);
        })
        .detach();
        cx.spawn(async move |cx| {
            let run: anyhow::Result<()> = async {
                bring_to_front();
                pause(cx, 1000).await;
                state.update(cx, |s, cx| {
                    let entries = serde_json::from_value(transcript()).unwrap();
                    s.receive_transcript_frame(halterio_doc::TranscriptFrame::Reset { reset: entries }, cx).unwrap();
                });
                let view = window
                    .update(cx, |shell, window, cx| shell.fixture_open_design(checkout.clone(), Some("designs/landing.html"), None, window, cx))?
                    .ok_or_else(|| anyhow::anyhow!("no design view"))?;
                let sink = seen.clone();
                cx.update(|cx| {
                    cx.subscribe(&view, move |_, event, _| {
                        if let DesignEvent::Message(BridgeMessage::Loaded(_)) = event {
                            sink.lock().unwrap().loads += 1;
                        }
                    })
                    .detach();
                });
                for _ in 0..100 {
                    if seen.lock().unwrap().loads > 0 {
                        break;
                    }
                    pause(cx, 100).await;
                }
                anyhow::ensure!(seen.lock().unwrap().loads > 0, "the design never loaded");
                pause(cx, 1500).await;
                let theme = if light { "light" } else { "dark" };
                capture(&output.join(format!("landing-shot-{theme}.png")))
            }
            .await;
            if let Err(error) = run {
                *result.lock().unwrap() = Some(format!("{error:#}"));
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    if let Some(error) = failure.lock().unwrap().take() {
        anyhow::bail!(error);
    }
    Ok(())
}
