//! Settings → Projects, isolated: three projects on this Mac, one wearing a
//! chosen glyph and one a chosen image, plus checkouts on a Studio (online)
//! and a Mac mini (offline). It opens on the list.
//! HALTERIO_PROJECTS_LIST=<menu|icon|rename|remove|text> opens a row's ⋯ menu,
//! its icon menu, the rename dialog or the remove confirmation on
//! HALTERIO_PROJECTS_ROW (a space id, default `backend`), or types `text` in
//! the search field. HALTERIO_PROJECTS_PICK=<space id> opens that project's
//! own settings (fieldnotes, backend or website; the knobs below open
//! backend's); HALTERIO_PROJECTS_ICON_MENU opens its icon menu;
//! HALTERIO_PALETTE_LIGHT the light appearance.
//! HALTERIO_PROJECTS_LONG_NAME adds `swops-tfmodule-keycloak-client-processes`
//! so the single-line Name field overflows. HALTERIO_PROJECTS_ACCOUNTS adds
//! two Claude Code and two Codex accounts on this computer, with backend
//! pinned to the work Claude account (Q11). HALTERIO_PROJECTS_ENVIRONMENT
//! fills New worktrees and Variables (IM17): a `.worktreeinclude`, three
//! variables, one shown; `=empty` shows neither, `=add` opens the add row.
//! `--capture <file.png>` saves the window there and quits. No engine runs.
use gpui::{
    AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Render, Styled, Window,
    WindowBounds, WindowOptions, div, px, size,
};
use halterio_ui::*;

/// The page on the theme's surface, so a light capture isn't drawn over a
/// transparent window.
struct Fixture {
    page: Entity<settings::projects::ProjectsPage>,
}

impl Render for Fixture {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx).clone();
        div()
            .size_full()
            .bg(theme.surface)
            .text_color(theme.text)
            .font_family(theme.font_sans.clone())
            .child(self.page.clone())
    }
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    // A stand-in logo for the image choice: a rounded orange tile.
    let logo = data.join("logo.png");
    image::RgbaImage::from_fn(64, 64, |x, y| {
        let (dx, dy) = ((x as i32 - 32).abs(), (y as i32 - 32).abs());
        if dx.max(dy) > 28 {
            image::Rgba([0, 0, 0, 0])
        } else if dx < 10 || dy < 10 {
            image::Rgba([255, 255, 255, 255])
        } else {
            image::Rgba([244, 114, 54, 255])
        }
    })
    .save(&logo)?;
    // The project's own settings: picked, or backend's for the knobs that
    // live there.
    let pick = std::env::var("HALTERIO_PROJECTS_PICK").ok().or_else(|| {
        [
            "HALTERIO_PROJECTS_ICON_MENU",
            "HALTERIO_PROJECTS_ACCOUNTS",
            "HALTERIO_PROJECTS_ENVIRONMENT",
            "HALTERIO_PROJECTS_LONG_NAME",
        ]
        .iter()
        .any(|knob| std::env::var_os(knob).is_some())
        .then(|| "backend".to_string())
    });
    let list = std::env::var("HALTERIO_PROJECTS_LIST").ok();
    let row = std::env::var("HALTERIO_PROJECTS_ROW").unwrap_or_else(|_| "backend".into());
    let capture = std::env::args()
        .skip_while(|arg| arg != "--capture")
        .nth(1)
        .map(std::path::PathBuf::from);
    let open_menu = std::env::var_os("HALTERIO_PROJECTS_ICON_MENU").is_some();
    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
            gpui_tokio::init(cx);
            halterio_editor::init(cx);
            let settings = settings::UiSettings::default();
            settings::init(settings.clone(), data.clone(), cx);
            // backend shares a repository with the Studio checkout: keyed by it.
            project_icon_overrides::set_glyph("repo:commit:backend", "terminal", Some(5), cx)
                .unwrap();
            project_icon_overrides::set_image("website", &logo, cx).unwrap();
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
            composer::init(cx, settings.composer_send_behavior);
            if std::env::var_os("HALTERIO_PROJECTS_ACCOUNTS").is_some() {
                agent_usage::seed(accounts(), cx);
            }
            let state = cx.new(|_| {
                let mut s = state::AppState::new();
                s.local_device_id = Some("local".into());
                s.spaces_synced = true;
                let mut ids = vec!["fieldnotes", "backend", "website"];
                if std::env::var_os("HALTERIO_PROJECTS_LONG_NAME").is_some() {
                    ids.push("swops-tfmodule-keycloak-client-processes");
                }
                let space = |id: &str, device: &str, path: String, repository: Option<&str>| {
                    serde_json::from_value(serde_json::json!({
                        "id": id,
                        "deviceId": device,
                        "path": path,
                        "repositoryId": repository,
                        "createdAt": "2026-09-08T00:00:00Z",
                    }))
                    .unwrap()
                };
                s.spaces = ids
                    .iter()
                    .map(|id| {
                        let repository = (*id == "backend").then_some("commit:backend");
                        space(
                            id,
                            "local",
                            format!("/Users/dana/GitSources/{id}"),
                            repository,
                        )
                    })
                    .collect();
                // The same backend repository on the Studio, and two more.
                s.spaces.extend([
                    space(
                        "studio-backend",
                        "studio",
                        "/Users/dana/Code/backend".into(),
                        Some("commit:backend"),
                    ),
                    space(
                        "design-system",
                        "studio",
                        "/Users/dana/Code/design-system".into(),
                        None,
                    ),
                    space(
                        "render-farm",
                        "mac-mini",
                        "/Volumes/Work/render-farm".into(),
                        None,
                    ),
                ]);
                s.devices = [
                    ("local", "Dana’s MacBook Pro", 0),
                    ("studio", "Studio", 0),
                    ("mac-mini", "Mac mini", 26),
                ]
                .iter()
                .map(|(id, name, hours_ago)| {
                    serde_json::from_value(serde_json::json!({
                        "id": id,
                        "name": name,
                        "platform": "macos",
                        "lastSeenAt": chrono::Utc::now() - chrono::TimeDelta::hours(*hours_ago),
                    }))
                    .unwrap()
                })
                .collect();
                // Sessions: three in backend, one in website.
                s.apply_chats(
                    [
                        ("c1", "backend"),
                        ("c2", "backend"),
                        ("c3", "backend"),
                        ("c4", "website"),
                    ]
                    .iter()
                    .map(|(id, space)| {
                        serde_json::from_value(serde_json::json!({
                            "id": id,
                            "deviceId": "local",
                            "title": null,
                            "archived": false,
                            "spaceId": space,
                            "createdAt": "2026-09-08T00:00:00Z",
                        }))
                        .unwrap()
                    })
                    .collect(),
                );
                s
            });
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            // Taller with the IM17 sections, which sit below the fold.
                            size(
                                px(900.),
                                px(
                                    if std::env::var_os("HALTERIO_PROJECTS_ENVIRONMENT").is_some() {
                                        860.
                                    } else {
                                        640.
                                    },
                                ),
                            ),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        let page = cx.new(|cx| {
                            let mut page = settings::projects::ProjectsPage::new(state, cx);
                            if let Some(pick) = &pick {
                                page.select_space(pick, cx);
                            } else if let Some(list) = &list {
                                page.fixture_list(list, &row, cx);
                            }
                            let pick = pick.clone().unwrap_or_else(|| "backend".into());
                            if open_menu {
                                page.fixture_open_icon_menu(cx);
                            }
                            if let Some(mode) = std::env::var_os("HALTERIO_PROJECTS_ENVIRONMENT") {
                                let empty = mode == "empty";
                                let snapshot =
                                    halterio_proto::worktree_env::ProjectEnvironmentSnapshot {
                                        space_id: pick.clone(),
                                        variables: if empty {
                                            Vec::new()
                                        } else {
                                            vec![
                                                "API_BASE_URL".into(),
                                                "DATABASE_URL".into(),
                                                "STRIPE_SECRET_KEY".into(),
                                            ]
                                        },
                                        worktree_include: !empty,
                                    };
                                let revealed = if empty {
                                    Vec::new()
                                } else {
                                    vec![("API_BASE_URL".into(), "http://localhost:4000".into())]
                                };
                                page.fixture_environment(snapshot, revealed, mode == "add", cx);
                            }
                            page
                        });
                        cx.new(|_| Fixture { page })
                    },
                )
                .expect("open the Projects fixture");
            cx.activate(true);
            if let Some(file) = capture.clone() {
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(1500))
                        .await;
                    let window: gpui::AnyWindowHandle = window.into();
                    let _ = window.update(cx, |_, w, cx| {
                        w.draw(cx).clear();
                        if let Ok(image) = w.render_to_image() {
                            image.save(&file).ok();
                        }
                    });
                    cx.update(|cx| cx.quit());
                })
                .detach();
            }
        });
    Ok(())
}

/// Two accounts each of Claude Code and Codex; backend runs on the work
/// Claude account.
fn accounts() -> halterio_proto::AgentAccountsSnapshot {
    let account = |id: &str, harness: &str, email: &str, active: bool| {
        serde_json::json!({
            "id": id, "harness": harness, "email": email, "planLabel": null,
            "active": active, "switchable": true,
        })
    };
    serde_json::from_value(serde_json::json!({
        "accounts": [
            account("0000000000000000", "claude-code", "dana@personal.dev", true),
            account("6f1d2c3b4a596877", "claude-code", "dana@company.com", false),
            account("0000000000000000", "codex", "dana@personal.dev", true),
            account("1122334455667788", "codex", "dana@company.com", false),
        ],
        "warnings": [],
        "projectAccounts": [
            { "project": "backend", "harness": "claude-code", "accountId": "6f1d2c3b4a596877" },
        ],
    }))
    .expect("fixture accounts")
}
