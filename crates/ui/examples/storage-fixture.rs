//! Settings → Storage, isolated: a laptop's session database, journals,
//! attachments and logs, six worktrees (in use, settled and clean, settled
//! with uncommitted changes, settled with a commit on no other branch, in
//! Recently deleted, and one whose session is gone) and the agents' own
//! files. `HALTERIO_STORAGE_CONFIRM` opens the Clean up confirmation;
//! `HALTERIO_STORAGE_EMPTY` shows a computer with nothing to clean up;
//! `HALTERIO_STORAGE_BOTTOM` scrolls to the end of the page;
//! `HALTERIO_PALETTE_LIGHT` the light appearance; `--capture <dir>` saves
//! `storage.png` there and quits. No engine runs.
//!
//! `cargo run -p halterio-ui --example storage-fixture --features storage-fixture`
use gpui::{
    AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Render, Styled, Window,
    WindowBounds, WindowOptions, div, px, size,
};
use halterio_proto::storage::{
    AgentFiles, Cleanable, SizedPath, StorageUsage, WorktreeOwner, WorktreeUsage,
};
use halterio_ui::*;

fn device(id: &str, name: &str, platform: &str, minutes: i64) -> halterio_proto::Device {
    serde_json::from_value(serde_json::json!({
        "id": id,
        "name": name,
        "platform": platform,
        "lastSeenAt": chrono::Utc::now(),
        "createdAt": chrono::Utc::now() - chrono::TimeDelta::minutes(minutes),
    }))
    .unwrap()
}

fn sized(path: &str, bytes: u64) -> SizedPath {
    SizedPath {
        path: path.into(),
        bytes,
        files: 1,
    }
}

fn worktree(
    name: &str,
    title: Option<&str>,
    owner: WorktreeOwner,
    kept: Option<&str>,
    bytes: u64,
) -> WorktreeUsage {
    WorktreeUsage {
        path: format!("/Users/me/.halterio/worktrees/halterio/{name}"),
        bytes,
        owner,
        session_id: title.map(|_| format!("chat-{name}")),
        title: title.map(str::to_owned),
        branch: Some(format!("halterio/{name}")),
        kept: kept.map(str::to_owned),
    }
}

fn usage(empty: bool) -> StorageUsage {
    let data = "/Users/me/Library/Application Support/Halterio";
    let store = format!("{data}/orgs/acme/me");
    let mut usage = StorageUsage {
        measured_at_ms: chrono::Utc::now().timestamp_millis(),
        database: sized(&format!("{store}/docs.sqlite3"), 182_400_000),
        database_reclaimable: 48_100_000,
        journals: sized(&format!("{store}/journals"), 96_300_000),
        orphan_journals: Cleanable {
            count: 14,
            bytes: 21_700_000,
        },
        uploads: sized(&format!("{store}/uploads"), 412_000_000),
        upload_staging: Cleanable {
            count: 1,
            bytes: 8_400_000,
        },
        logs: sized(&format!("{data}/logs"), 12_900_000),
        agent_installs: sized("/Users/me/.halterio/adapters", 486_000_000),
        unused_installs: Cleanable {
            count: 2,
            bytes: 61_000_000,
        },
        worktrees: vec![
            worktree(
                "brave-otter",
                Some("Fix the flaky sync test"),
                WorktreeOwner::Active,
                None,
                2_310_000_000,
            ),
            worktree(
                "quiet-lynx",
                Some("Profile cold start"),
                WorktreeOwner::Settled,
                None,
                1_840_000_000,
            ),
            worktree(
                "amber-fox",
                Some("Try a lighter sidebar"),
                WorktreeOwner::Settled,
                Some("It has uncommitted changes in 3 files"),
                1_120_000_000,
            ),
            worktree(
                "tidy-wren",
                Some("Draft the 0.7.0 release notes"),
                WorktreeOwner::Settled,
                Some("1 commit isn\u{2019}t on any other branch"),
                640_000_000,
            ),
            worktree(
                "calm-heron",
                Some("Port Annotate to Linux"),
                WorktreeOwner::RecentlyDeleted,
                None,
                905_000_000,
            ),
            worktree("swift-moth", None, WorktreeOwner::Gone, None, 2_020_000_000),
            worktree(
                "bold-kite",
                None,
                WorktreeOwner::Unknown,
                Some("No session here knows it"),
                760_000_000,
            ),
        ],
        agent_files: vec![
            AgentFiles {
                agent: "Claude Code".into(),
                size: sized("/Users/me/.claude/projects", 3_480_000_000),
            },
            AgentFiles {
                agent: "Codex".into(),
                size: sized("/Users/me/.codex/sessions", 512_000_000),
            },
        ],
        in_sync: true,
    };
    if empty {
        usage.database_reclaimable = 0;
        usage.orphan_journals = Cleanable::default();
        usage.upload_staging = Cleanable::default();
        usage.unused_installs = Cleanable::default();
        usage.worktrees.retain(|w| !w.removable());
    }
    usage
}

struct Fixture {
    page: Entity<settings::storage::StoragePage>,
}

impl Render for Fixture {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx).clone();
        div()
            .size_full()
            .bg(theme.bg)
            .text_color(theme.text)
            .child(self.page.clone())
    }
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    let confirm = std::env::var_os("HALTERIO_STORAGE_CONFIRM").is_some();
    let empty = std::env::var_os("HALTERIO_STORAGE_EMPTY").is_some();
    let bottom = std::env::var_os("HALTERIO_STORAGE_BOTTOM").is_some();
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
            composer::init(cx, settings.composer_send_behavior);
            let state = cx.new(|_| {
                let mut s = state::AppState::new();
                s.local_device_id = Some("dev-laptop".into());
                s.devices = vec![
                    device("dev-laptop", "MacBook Pro", "macos", 90),
                    device("dev-tower", "Workstation", "linux", 60),
                    device("dev-phone", "iPhone", "ios", 30),
                ];
                s
            });
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(900.), px(840.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        let page = cx.new(|cx| {
                            let mut page = settings::storage::StoragePage::new(state, cx);
                            page.fixture_usage(usage(empty), confirm, cx);
                            if bottom {
                                page.fixture_scroll_to_bottom(cx);
                            }
                            page
                        });
                        cx.new(|_| Fixture { page })
                    },
                )
                .expect("open the Storage fixture");
            cx.activate(true);
            if let Some(dir) = capture.clone() {
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(1500))
                        .await;
                    let _ = std::fs::create_dir_all(&dir);
                    let window: gpui::AnyWindowHandle = window.into();
                    let _ = window.update(cx, |_, w, cx| {
                        w.draw(cx).clear();
                        if let Ok(image) = w.render_to_image() {
                            image.save(dir.join("storage.png")).ok();
                        }
                    });
                    cx.update(|cx| cx.quit());
                })
                .detach();
            }
        });
    Ok(())
}
