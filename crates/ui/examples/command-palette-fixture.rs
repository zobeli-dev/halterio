//! Isolated, offline command palette screenshot fixture. Run on a dedicated display.
//! HALTERIO_PALETTE_DRAFTS seeds three saved drafts and opens the palette on the Drafts tab (=all on the All tab, =empty with none saved, =applied brings the newest into the composer, =tab leaves the palette shut to show the composer's Drafts tab, =tray opens that tab, =canvas and =canvas-tray do the same on the new-session canvas).
//! HALTERIO_PALETTE_MESSAGES opens the palette on "rollback" with canned message matches (IM5).
//! HALTERIO_PALETTE_SEARCH=<query> opens a search, optionally on HALTERIO_PALETTE_TAB=sessions|commands|files|drafts.
//! HALTERIO_FIXTURE_SIZE=WxH sizes the window (default 1100x800).
//! HALTERIO_PALETTE_LARGE uses the largest interface type size.
//! With any of these, `--capture <dir>` saves `<state>.png` and quits, which also works with the screen locked. Build with `--features devices-settings-fixture` (it needs gpui's test-support).
use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
use halterio_ui::*;

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    let drafts = std::env::var("HALTERIO_PALETTE_DRAFTS").ok();
    let search = std::env::var("HALTERIO_PALETTE_SEARCH").ok();
    let messages = std::env::var_os("HALTERIO_PALETTE_MESSAGES").is_some();
    let tab = match std::env::var("HALTERIO_PALETTE_TAB").as_deref() {
        Ok("sessions") => 1,
        Ok("commands") => 2,
        Ok("files") => 3,
        Ok("drafts") => 4,
        _ => 0,
    };
    #[cfg(feature = "devices-settings-fixture")]
    let capture = std::env::args().skip_while(|arg| arg != "--capture").nth(1).map(std::path::PathBuf::from);
    if drafts.as_deref().is_some_and(|what| what != "empty") { seed_drafts(&data)?; }
    gpui_platform::application().with_assets(icons::Assets).run(move |cx| {
        gpui_tokio::init(cx); halterio_editor::init(cx);
        let mut settings = settings::UiSettings::default();
        settings.sidebar_show_branch = true;
        if std::env::var_os("HALTERIO_PALETTE_LARGE").is_some() {
            settings.ui_font_size = *typography::UiFontSize::ALL.last().unwrap();
        }
        settings.save(&data).unwrap();
        settings::init(settings.clone(), data.clone(), cx);
        let fonts = typography::register_fonts(cx);
        typography::init(settings.ui_font_family.clone(), settings.ui_font_size, settings.terminal_font_family.clone(), settings.terminal_font_size, settings.code_font_family.clone(), settings.code_font_size, fonts, cx);
        theme_library::init(data.clone(), cx);
        appearance::init(if std::env::var_os("HALTERIO_PALETTE_LIGHT").is_some() { appearance::AppearanceMode::Light } else { appearance::AppearanceMode::Dark }, settings.theme_selection, settings.accent, settings.surface, cx);
        history::init(settings.git_history_columns, settings.git_history_column_widths,
            settings.git_history_column_order, settings.git_history_author_display, cx);
        composer::init(cx, settings.composer_send_behavior); terminal::panel::init(cx); app_menus::init(cx);
        let state = cx.new(|_| {
            let mut s = state::AppState::new();
            s.connection = halterio_proto::view::ConnectionStatus::Ready;
            s.workspace_scope = Some(halterio_proto::WorkspaceScope::Local);
            s.local_device_id = Some("local".into());
            s.devices = vec![serde_json::from_value(serde_json::json!({"id":"local","name":"This device","platform":std::env::consts::OS,"lastSeenAt":null})).unwrap()];
            s.selected_chat = Some("browser-fixture".into()); s.selected_space = Some("project".into());
            s.auto_selected = true; s.chats_synced = true; s.spaces_synced = true;
            s.spaces = vec![serde_json::from_value(serde_json::json!({"id":"project","deviceId":"local","path":"/tmp/fieldnotes","createdAt":"2026-09-08T00:00:00Z"})).unwrap()];
            s.chats = vec![serde_json::from_value(serde_json::json!({"id":"browser-fixture","deviceId":"local","spaceId":"project","title":"Build the Fieldnotes workspace","archived":false,"createdAt":"2026-09-08T00:00:00Z","config":{"harness":"claude-code","model":"claude-sonnet-4-6","reasoning":null,"sandbox":"workspace-write"}})).unwrap()];

            for (ix, title) in ["Polish the command palette", "Fix authentication redirects", "Add deployment status", "Review pull request comments", "Improve keyboard navigation", "Update project documentation", "Refine composer spacing", "Audit chat sync", "Build settings search"].iter().enumerate() {
                let mut chat = s.chats[0].clone();
                chat.id = format!("chat-{ix}");
                chat.title = Some((*title).into());
                chat.branch = Some(format!("fieldnotes/{}", title.to_lowercase().replace(' ', "-")));
                chat.source_context = Some(halterio_proto::ConversationSourceContext {
                    checkout_id: "fixture-checkout".into(), repo_root: "/tmp/fieldnotes".into(),
                    cwd: "/tmp/fieldnotes".into(), branch: chat.branch.clone().unwrap(),
                    head_sha: None, observed_at: chrono::Utc::now(),
                });
                chat.created_at = chrono::Utc::now() - chrono::Duration::minutes((ix as i64 + 1) * 17);
                s.chats.push(chat);
            }
            s
        });
        let boot = EngineBootConfig { data_dir: data, ipc_port: 0, edge_url: String::new(), edge_token: None, org_id: None, workos_client_id: None, default_harness: HarnessId::ClaudeCode };
        let window = cx.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(gpui::point(px(12.),px(30.)), {
                let (w, h) = std::env::var("HALTERIO_FIXTURE_SIZE").ok()
                    .and_then(|v| { let (w, h) = v.split_once('x')?; Some((w.parse().ok()?, h.parse().ok()?)) })
                    .unwrap_or((1100., 800.));
                size(px(w), px(h))
            }))),
            titlebar: Some(gpui::TitlebarOptions { title: None, appears_transparent: true, traffic_light_position: Some(gpui::point(px(14.),px(14.))) }),
            app_owns_titlebar_drag: true,
            ..Default::default()
        }, |window, cx| {
            window.set_rem_size(px(typography::font_size(cx).pixels()));
            cx.new(|cx| shell::Shell::new(state.clone(), boot, cx))
        }).unwrap();
        state.update(cx, |_, cx| cx.notify());
        let fixture_state = state.clone();
        let scene = if messages { Some("messages".into()) } else if search.is_some() { Some("search".into()) } else { drafts };
        if let Some(what) = scene {
            cx.spawn(async move |cx| {
                // After the first frame, once the shell's handlers are mounted and the store has loaded.
                cx.background_executor().timer(std::time::Duration::from_millis(800)).await;
                let composer_only = matches!(what.as_str(), "tab" | "tray" | "canvas" | "canvas-tray");
                window.update(cx, |shell, window, cx| {
                    if what == "applied" {
                        shell.fixture_apply_draft("newest".into(), window, cx);
                        return;
                    }
                    if what.starts_with("canvas") { fixture_state.update(cx, |s, cx| s.select_chat(None, cx)); }
                    if what.ends_with("tray") { shell.fixture_open_drafts(cx); }
                    if !composer_only { window.dispatch_action(Box::new(shell::ToggleCommandPalette), cx); }
                }).ok();
                cx.background_executor().timer(std::time::Duration::from_millis(300)).await;
                if messages || search.is_some() {
                    window.update(cx, |shell, _, cx| {
                        let hits = if messages { message_hits() } else { Vec::new() };
                        shell.fixture_palette_messages(search.as_deref().unwrap_or("rollback"), hits, false, cx);
                    }).ok();
                }
                // The tab's action needs the palette in the frame, and a hidden window draws none by itself.
                let window: gpui::AnyWindowHandle = window.into();
                window.update(cx, |_, window, cx| {
                    if what != "all" && what != "applied" && !composer_only {
                        window.draw(cx).clear();
                        let index = if messages || search.is_some() { tab } else { 4 };
                        window.dispatch_action(Box::new(shell::SelectPaletteTab(index)), cx);
                    }
                }).ok();
                #[cfg(feature = "devices-settings-fixture")]
                if let Some(dir) = capture {
                    cx.background_executor().timer(std::time::Duration::from_millis(1200)).await;
                    let _ = std::fs::create_dir_all(&dir);
                    let _ = window.update(cx, |_, w, cx| {
                        w.draw(cx).clear();
                        if let Ok(image) = w.render_to_image() { image.save(dir.join(format!("{what}.png"))).ok(); }
                    });
                    cx.update(|cx| cx.quit());
                }
            }).detach();
        }
        cx.activate(true);
    });
    Ok(())
}

/// What `SearchMessages` would answer for "rollback" over the fixture's sessions.
fn message_hits() -> Vec<halterio_proto::message_search::MessageSearchHit> {
    use halterio_proto::message_search::{MessageAuthor, MessageSearchHit};
    let hit = |chat: &str, author, snippet: &str, minutes: i64, matches| {
        let start = snippet.find("rollback").unwrap_or(0) as u32;
        MessageSearchHit {
            chat_id: chat.into(), entry_id: format!("{chat}-entry"), author,
            created_at: (chrono::Utc::now() - chrono::Duration::minutes(minutes)).timestamp_millis(),
            snippet: snippet.into(), ranges: vec![(start, start + 8)], matches,
        }
    };
    vec![
        hit("chat-2", MessageAuthor::Assistant, "…if the health check fails, the rollback restores the previous release within a minute…", 40, 4),
        hit("chat-1", MessageAuthor::User, "Can we keep the old redirect around so a rollback doesn’t log everyone out?", 95, 1),
        hit("chat-6", MessageAuthor::Assistant, "…documented the rollback steps in docs/operations.md and linked them from the README…", 60 * 26, 2),
    ]
}

/// The folders `composer::draft_store` reads at start.
fn seed_drafts(data: &std::path::Path) -> anyhow::Result<()> {
    let image = data.join("composer-drafts").join("newest");
    std::fs::create_dir_all(&image)?;
    std::fs::write(image.join("attachment-0"), PIXEL)?;
    let seeds = [
        ("newest", 12, serde_json::json!({
            "text": "Why does the login page flash white on [Image 1](halterio-image:1)? Compare it with the staging build",
            "project": "fieldnotes", "chat": "Fix authentication redirects",
            "attachments": [{"name": "Image 1.png", "mention": 1, "bytes": PIXEL.len()}],
        })),
        ("older", 190, serde_json::json!({
            "text": "Move the sync settings into their own page\n\nKeep the old route as a redirect.",
            "project": "fieldnotes", "chat": "Build settings search", "attachments": [],
        })),
        ("oldest", 60 * 30, serde_json::json!({
            "text": "", "project": null, "chat": null,
            "attachments": [{"name": "crash.log", "mention": null, "bytes": 0}, {"name": "trace.json", "mention": null, "bytes": 0}],
        })),
    ];
    for (id, minutes, mut draft) in seeds {
        let folder = data.join("composer-drafts").join(id);
        std::fs::create_dir_all(&folder)?;
        draft["savedAt"] = serde_json::json!(chrono::Utc::now() - chrono::Duration::minutes(minutes));
        draft["appshots"] = serde_json::json!([]);
        std::fs::write(folder.join("draft.json"), serde_json::to_vec(&draft)?)?;
        if id == "oldest" {
            std::fs::write(folder.join("attachment-0"), "")?;
            std::fs::write(folder.join("attachment-1"), "")?;
        }
    }
    Ok(())
}

/// Any small PNG, to show in the strip.
const PIXEL: &[u8] = include_bytes!("../assets/file-icons/files/nuxt.png");
