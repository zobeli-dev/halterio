//! halterio-ui — the gpui viewport. Shell, sidebar, conversation, composer, terminal,
//! diff pane.
//!
//! Design: ARCHITECTURE.md §4; animation catalog docs/research/feature-inventory.md
//! §1.12; virtualization/markdown techniques docs/research/mugen-pretext.md.
//!
//! M3a foundation:
//! - [`theme`] — always-dark monochrome theme (oklch-derived neutrals), a gpui Global;
//! - [`motion`] — the halterio animation catalog over gpui `Animation` + cubic-bezier;
//! - [`state`] — `AppState` entity + `EngineHandle` (connect-or-embed engine);
//! - [`settings`] — persisted pane widths/collapse flags;
//! - [`shell`] — sidebar + main panel + right-pane scaffold + gate;
//! - [`loaders`] — halterio pulse loader, gradient spinner, boot splash.

pub mod account_lock;
mod account_usage;
pub mod agent_dialog;
pub mod agent_usage;
pub mod app_menus;
pub mod app_update;
pub mod appearance;
// Halterio: Annotate, narrated screen recordings (docs/design/annotate.md).
pub mod annotate;
mod asset_http;
pub mod attachments;
pub mod automations;
pub mod badges;
pub mod brand_mark;
pub mod browser;
pub mod canvas_hero;
pub mod change_requests;
pub mod changes;
pub mod cloud;
pub mod cloud_boot;
pub mod cloud_plan_connect;
pub mod cloud_computers;
pub mod cloud_providers;
pub mod cloud_screen;
pub mod cloud_sandbox;
pub mod cloud_use;
// Halterio: a session's programs, agent-started terminals (DAN-113).
pub mod chat_programs;
mod comment_ui;
pub mod comments;
pub mod composer;
// Halterio: customizations an agent writes (docs/customizations.md).
pub mod customizations;
mod computer_use_command;
mod design_command;
mod drag_scroll;
pub mod computer_use_feed;
pub mod design;
mod composer_dock;
mod composer_markdown;
mod context_usage;
mod dictation;
#[cfg(feature = "voice-settings-fixture")]
pub use dictation::fixture as voice_settings_fixture;
mod read_aloud;
pub mod edge_fade;
pub mod external_apps;
pub mod rounded_clip;
pub mod file_icons;
pub mod files;
pub mod frost;
mod glass;
mod haptics;
pub mod history;
pub mod html_frame;
pub mod html_page;
pub mod http_request;
pub mod icons;
pub(crate) mod image_media;
pub(crate) mod image_viewer;
pub mod links;
pub mod open_folder_link;
pub mod loaders;
pub mod log_report;
pub mod markdown;
pub mod motion;
mod new_thread_background_effects;
mod new_thread_background_image;
mod new_thread_background_mask;
mod new_thread_background_motion;
#[cfg(target_os = "macos")]
mod new_thread_background_video;
mod notice;
mod open_app_icons;
pub use halterio_notify as notify;
pub mod onboarding;
pub mod orb;
pub mod overscroll;
pub mod performance;
pub mod pickers;
pub mod popover;
pub mod confirm_dialog;
mod continued;
pub mod project_removal;
pub mod project_actions;
pub mod prompt_library;
pub mod project_icon_overrides;
pub mod pull_request_detail;
mod pull_request_inline;
mod pull_request_media;
mod pull_request_readiness;
mod pull_request_scope;
mod pull_request_skeleton;
mod pull_request_summary;
#[cfg(test)]
mod pull_request_test_support;
#[cfg(test)]
mod source_lints;
pub mod pull_requests;
pub mod goal_strip;
pub mod waiting_line;
pub mod limit_resume;
pub mod turn_retry;
pub mod subagent_controls;
pub mod idle_resume;
pub mod queue;
pub mod rail;
pub mod remote_access;
pub mod fork_marker;
pub mod new_divider;
pub mod handoff_card;
pub mod result_card;
pub mod render_counts;
mod roll_text;
pub mod running_pill;
pub mod secret_request;
pub mod session_export;
pub mod settings;
pub mod settings_search;
pub mod simulators;
pub mod shell;
mod side_chat_device;
pub mod sound;
pub mod ssh_remote;
pub mod startup_trace;
pub mod state;
pub(crate) mod surface_chrome;
pub mod syntax_cache;
pub mod terminal;
mod todo_panel;
pub(crate) mod tool_images;
pub mod theme;
pub mod theme_library;
pub mod toast;
pub mod transcript;
pub mod typography;
mod url_handoff;
pub mod user_error;
pub mod visuals;
pub mod whats_new;
pub mod voice;
mod workspace_links;

use std::path::PathBuf;

use futures::StreamExt as _;
use gpui::{App, AppContext as _, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};
use halterio_engine::managed_tray;

pub use state::EngineBootConfig;

/// The app's image transport (public HTTPS only, bounded), for fixtures that
/// render remote images such as avatars the way the app does.
pub fn asset_http_client(
    runtime: tokio::runtime::Handle,
) -> std::sync::Arc<dyn gpui::http_client::HttpClient> {
    asset_http::AssetHttpClient::new(runtime)
}
pub use halterio_proto::HarnessId;

/// Everything the headed binary passes in (config/env resolution lives in
/// `apps/halterio`, not here).
#[derive(Debug, Clone)]
pub struct UiConfig {
    /// Data directory — engine stores + `ui-settings.json`.
    pub data_dir: PathBuf,
    /// Localhost IPC port: connect if an engine daemon is listening, embed if not.
    pub ipc_port: u16,
    /// Edge base URL for the embedded engine.
    pub edge_url: String,
    /// Edge bearer; `None` runs offline.
    pub edge_token: Option<String>,
    /// Workspace org override for explicit dev-mode runs.
    pub org_id: Option<String>,
    /// WorkOS client id; `Some` makes the embedded headed engine require a
    /// production session before opening identity-scoped stores.
    pub workos_client_id: Option<String>,
    /// Harness for doc-command runs until per-chat config lands (M4).
    pub default_harness: HarnessId,
    /// Conversation URL passed by the OS on a cold launch.
    pub initial_url: Option<String>,
}

impl UiConfig {
    fn boot(&self) -> EngineBootConfig {
        EngineBootConfig {
            data_dir: self.data_dir.clone(),
            ipc_port: self.ipc_port,
            edge_url: self.edge_url.clone(),
            edge_token: self.edge_token.clone(),
            org_id: self.org_id.clone(),
            workos_client_id: self.workos_client_id.clone(),
            default_harness: self.default_harness,
        }
    }
}

/// What a dock-icon reopen needs to rebuild the main window after ⌘W closed it
/// (macOS keeps the process alive with just the menu bar, like zed).
struct ReopenState {
    state: gpui::Entity<state::AppState>,
    boot: EngineBootConfig,
}

impl gpui::Global for ReopenState {}

/// Run the headed app: tokio bridge up, engine bootstrap kicked off (probe →
/// connect-or-embed), 1320×880 window (min 640×480) with [`shell::Shell`] as the
/// root view, boot splash overlaid until the engine reports ready.
pub fn run_app(config: UiConfig) {
    startup_trace::mark("run-app");
    // A link for the Halterio that is already up (a clicked banner, a
    // `halterio://` link) opens there, not in a second app.
    if let Some(url) = &config.initial_url
        && url_handoff::hand_off(&config.data_dir, url)
    {
        return;
    }
    // Retain ownership for the whole application lifetime. The bridge's
    // default runtime has only two workers, insufficient for a desktop engine.
    let runtime = tokio::runtime::Runtime::new().expect("desktop Tokio runtime");
    let runtime_handle = runtime.handle().clone();
    // Sessions run in the background engine, which outlives this window
    // (and posts the desktop banners); embedding stays the fallback, or the
    // choice with HALTERIO_EMBED_ENGINE=1. Connecting (and starting it when
    // nothing serves the port) begins first thing, so the engine loads while
    // the UI framework and the window come up.
    if std::env::var_os("HALTERIO_EMBED_ENGINE")
        .is_none_or(|value| value.is_empty() || value == "0")
    {
        state::launch_background_engine();
        state::start_bootstrap_early(&runtime_handle, config.boot());
    }
    let app = gpui_platform::application()
        .with_assets(icons::Assets)
        .with_http_client(asset_http::AssetHttpClient::new(runtime_handle.clone()));
    let (url_tx, mut url_rx) = futures::channel::mpsc::unbounded::<String>();
    let callback_tx = url_tx.clone();
    app.on_open_urls(move |urls| {
        for url in urls {
            let _ = callback_tx.unbounded_send(url);
        }
    });
    if let Some(url) = config.initial_url.clone() {
        let _ = url_tx.unbounded_send(url);
    }
    url_handoff::listen(&config.data_dir, url_tx.clone());
    // Dock-icon click with no window (⌘W closed it): rebuild the main window
    // around the still-running engine — zed does the same via `on_reopen`
    // (crates/zed/src/main.rs `app.on_reopen`).
    app.on_reopen(|cx| {
        if cx.windows().is_empty()
            && let Some(reopen) = cx.try_global::<ReopenState>()
        {
            let (state, boot) = (reopen.state.clone(), reopen.boot.clone());
            open_main_window(state, boot, cx);
        }
    });
    app.run(move |cx: &mut App| {
        startup_trace::mark("app-run");
        gpui_tokio::init_from_handle(cx, runtime_handle);
        halterio_editor::init(cx);
        let data_dir = config.boot().data_dir.clone();
        let ui_settings = settings::UiSettings::load(&data_dir);
        settings::init(ui_settings.clone(), data_dir.clone(), cx);
        // Before anything saves settings: a fresh install has none yet.
        whats_new::init(&data_dir, cx);
        // Connect first: probing and attaching to the engine runs on Tokio,
        // overlapping font, theme and window setup instead of following it.
        let state = cx.new(|cx| {
            let mut state = state::AppState::new();
            state.watch_clock_transitions(cx);
            state
        });
        let url_state = state.clone();
        cx.spawn(async move |cx| {
            while let Some(url) = url_rx.next().await {
                // The background engine's menu bar / tray icon.
                match url.trim_end_matches('/') {
                    managed_tray::OPEN_LINK => {
                        let _ = cx.update(|cx| raise_main_window(cx, |_, _| {}));
                        continue;
                    }
                    managed_tray::NEW_SESSION_LINK => {
                        let _ = cx.update(open_new_session);
                        continue;
                    }
                    _ => {}
                }
                // A folder to open as a project: `halterio://open/folder?path=`
                // or a `file://` URL (Open With, `open -a Halterio <folder>`).
                if open_folder_link::is_open_folder_link(&url) {
                    match open_folder_link::folder_from_link(&url) {
                        Ok(path) => {
                            // A link that launched the app comes in before its
                            // window opens: wait for it rather than drop it.
                            for _ in 0..240 {
                                if cx.update(has_main_window) {
                                    break;
                                }
                                cx.background_executor()
                                    .timer(std::time::Duration::from_millis(250))
                                    .await;
                            }
                            let _ = cx.update(|cx| {
                                raise_main_window(cx, move |shell, cx| shell.open_folder(path, cx))
                            });
                        }
                        Err(reason) => {
                            crate::user_error::log("open the folder link", reason);
                            let _ = cx.update(|cx| {
                                crate::toast::error(cx, format!("Couldn’t open that folder: {reason}."))
                            });
                        }
                    }
                    continue;
                }
                // A Halterio settings page (docs/design/waiting.md):
                // `halterio://settings/computer-use`.
                if let Some(section) = waiting_line::settings_place(&url) {
                    let _ = cx.update(|cx| {
                        raise_main_window(cx, move |shell, cx| shell.open_settings(section, cx))
                    });
                    continue;
                }
                // A banner the background engine posted, clicked: the engine
                // opens the app on `halterio://notification/<target>`.
                if let Some(target) = notify::link_target(&url) {
                    let target = target.to_owned();
                    let _ = cx.update(|cx| open_notification_target(target, &url_state, cx));
                    continue;
                }
                url_state.update(cx, |state, cx| state.open_deep_link(&url, cx));
            }
        })
        .detach();
        // Banner clicks land on the notified chat. The AppKit delegate fires
        // mid-event, so hop through a channel rather than updating inline.
        let (click_tx, mut click_rx) = futures::channel::mpsc::unbounded::<String>();
        notify::on_click(move |chat_id| {
            let _ = click_tx.unbounded_send(chat_id);
        });
        let click_state = state.clone();
        cx.spawn(async move |cx| {
            while let Some(target) = click_rx.next().await {
                let _ = cx.update(|cx| open_notification_target(target, &click_state, cx));
            }
        })
        .detach();
        // The background engine (started above) posts the desktop banners;
        // an embedded one posts them itself.
        halterio_engine::desktop_notify::enable();
        state::AppState::bootstrap(state.clone(), config.boot(), cx);
        let font_availability = typography::register_fonts(cx);
        // Typography first: theme installation reads the effective family, so
        // the first frame has the final font and palette without a flash.
        typography::init(
            ui_settings.ui_font_family.clone(),
            ui_settings.ui_font_size,
            ui_settings.terminal_font_family.clone(),
            ui_settings.terminal_font_size,
            ui_settings.code_font_family.clone(),
            ui_settings.code_font_size,
            font_availability,
            cx,
        );
        startup_trace::mark("fonts");
        theme_library::init(data_dir.clone(), cx);
        appearance::init(
            ui_settings.appearance,
            ui_settings.theme_selection,
            ui_settings.accent,
            ui_settings.surface,
            cx,
        );
        history::init(
            ui_settings.git_history_columns,
            ui_settings.git_history_column_widths,
            ui_settings.git_history_column_order,
            ui_settings.git_history_author_display,
            cx,
        );
        motion::init(
            ui_settings.reduce_motion,
            ui_settings.pause_animations_in_background,
            cx,
        );
        composer::init(cx, ui_settings.composer_send_behavior);
        terminal::panel::init(cx);
        app_menus::init(cx);
        app_update::AppUpdate::init(config.boot().edge_url, data_dir.clone(), cx);
        // IM23: restart to update when idle, while an update is staged.
        shell::idle_update::init(cx);
        // Another device's `ApplyUpdate`, handed to this app by its engine.
        shell::remote_update::init(state.clone(), cx);
        cx.register_url_scheme("halterio").detach();


        // Graceful teardown: an in-process engine drains live runs and flushes
        // doc snapshots before the process exits (remote engines outlive us).
        let quit_state = state.clone();
        cx.on_app_quit(move |cx| {
            settings::flush(cx);
            app_update::install_on_quit(cx);
            // The background engine outlives this app: banners resume at
            // once rather than after the last focus report goes stale.
            let unfocus = quit_state.read(cx).viewport_closing();
            let shutdown =
                quit_state.read(cx).engine().cloned().map(|handle| {
                    gpui_tokio::Tokio::spawn(cx, async move { handle.shutdown().await })
                });
            async move {
                if let Some(unfocus) = unfocus {
                    unfocus.await;
                }
                if let Some(task) = shutdown {
                    let _ = task.await;
                }
            }
        })
        .detach();

        cx.set_global(ReopenState {
            state: state.clone(),
            boot: config.boot(),
        });
        state.update(cx, |state, cx| state.attach_bootstrapped_engine(cx));
        let menus_state = state.clone();
        open_main_window(state, config.boot(), cx);
        startup_trace::mark("window");
        annotate::init(config.boot().data_dir, cx);
        // Native menu bar — macOS gets the standard app menu (About/Services/
        // Hide/Quit ⌘Q), Edit clipboard verbs routed to the focused input, and
        // a Window menu (⌘M/⌘W). Without this, `NSApp.mainMenu` stays nil: no
        // Cmd+Q, and nothing for the system menu bar to show. Set after
        // `open_main_window` because `Shell::new` ran `apply_keymap`
        // synchronously, so `set_menus` reads the final bindings for the ⌘-key
        // equivalents (gpui snapshots the keymap at set time).
        //
        // And only once the workspace shows its first content (at most 2 s
        // in): on macOS 26 an Edit menu makes AppKit load Writing Tools and
        // some 490 libraries behind it, about 200 ms on the main thread that
        // otherwise holds up the session a launch opens.
        cx.spawn(async move |cx| {
            const POLL: std::time::Duration = std::time::Duration::from_millis(25);
            const AT_MOST: std::time::Duration = std::time::Duration::from_secs(2);
            let deadline = std::time::Instant::now() + AT_MOST;
            while std::time::Instant::now() < deadline
                && !cx.update(|cx| menus_state.read(cx).first_content_shown())
            {
                cx.background_executor().timer(POLL).await;
            }
            cx.update(|cx| cx.set_menus(app_menus::app_menus()));
            startup_trace::mark("menus");
        })
        .detach();
        cx.activate(true);
    });
}

/// Bring Halterio forward, reopening the main window first if ⌘W closed it.
pub(crate) fn activate_main_window(cx: &mut App) {
    cx.activate(true);
    if cx.windows().is_empty()
        && let Some(reopen) = cx.try_global::<ReopenState>()
    {
        let (state, boot) = (reopen.state.clone(), reopen.boot.clone());
        open_main_window(state, boot, cx);
    }
}

/// "New session" from the engine's menu bar / tray icon: bring Halterio
/// forward on the new-session canvas.
fn open_new_session(cx: &mut App) {
    raise_main_window(cx, |shell, cx| shell.open_new_session_from_link(cx));
}

/// Whether the main window is open.
fn has_main_window(cx: &mut App) -> bool {
    cx.windows()
        .into_iter()
        .any(|window| window.downcast::<shell::Shell>().is_some())
}

/// Bring the main window forward, then `then` on its shell. Activating the
/// window itself, not only the app: on Windows `cx.activate` does nothing,
/// so a minimized or covered window would stay where it was.
fn raise_main_window(
    cx: &mut App,
    then: impl FnOnce(&mut shell::Shell, &mut gpui::Context<shell::Shell>),
) {
    activate_main_window(cx);
    let shell = cx
        .windows()
        .into_iter()
        .find_map(|window| window.downcast::<shell::Shell>());
    if let Some(shell) = shell {
        let _ = shell.update(cx, |shell, window, cx| {
            window.activate_window();
            then(shell, cx);
        });
    }
}

/// A clicked banner: bring Halterio forward on its chat or settings destination,
/// reopening the main window first if ⌘W closed it.
fn open_notification_target(target: String, state: &gpui::Entity<state::AppState>, cx: &mut App) {
    activate_main_window(cx);
    let shell = cx
        .windows()
        .into_iter()
        .find_map(|window| window.downcast::<shell::Shell>());
    match shell {
        Some(shell) => {
            let _ = shell.update(cx, |shell, window, cx| {
                window.activate_window();
                if target == notify::AGENT_UPDATES_TARGET {
                    shell.open_settings(shell::SettingsSection::Harnesses, cx);
                } else if target == notify::ACCOUNT_DEVICES_TARGET {
                    shell.open_settings(shell::SettingsSection::RemoteAccess, cx);
                } else {
                    shell.open_chat_for_attention(target, cx);
                }
            });
        }
        None if target != notify::AGENT_UPDATES_TARGET
            && target != notify::ACCOUNT_DEVICES_TARGET =>
        {
            state.update(cx, |state, cx| {
                // A side chat's banner: the top of its tree is the session to
                // land on (its parent, unless that is a side chat too).
                let root = halterio_proto::orchestration::root_of(&target, &state.chats);
                state.select_chat(Some(root), cx)
            })
        }
        None => {}
    }
}

fn restored_main_window_bounds(cx: &App) -> (Bounds<gpui::Pixels>, Option<gpui::DisplayId>) {
    let fallback = (Bounds::centered(None, size(px(1320.), px(880.)), cx), None);
    let Some(saved) = settings::current(cx).window_geometry else {
        return fallback;
    };
    let displays = cx.displays();
    let primary = cx
        .primary_display()
        .and_then(|primary| {
            displays
                .iter()
                .position(|display| display.id() == primary.id())
        })
        .unwrap_or(0);
    let geometries: Vec<_> = displays
        .iter()
        .map(|display| {
            let mut geometry = settings::WindowGeometry::from_bounds(display.visible_bounds());
            geometry.display_uuid = display.uuid().ok();
            geometry
        })
        .collect();
    saved
        .restore(&geometries, primary)
        .map_or(fallback, |(index, geometry)| {
            (geometry.bounds(), Some(displays[index].id()))
        })
}

fn save_main_window_geometry(window: &gpui::Window, cx: &mut App) {
    save_window_geometry(window, true, cx);
}

/// `query_display: false` keeps the display recorded by the last bounds
/// change. The close path must not query displays: on X11 the should-close
/// callback runs while the platform client is mutably borrowed, and the
/// display lookup panicked — killing the app before its quit hooks (engine
/// drain, install-on-quit) could run.
fn save_window_geometry(window: &gpui::Window, query_display: bool, cx: &mut App) {
    if window.is_fullscreen() {
        return;
    }
    // macos infers maximization from screen-sized bounds, including ordinary
    // windows; other desktop backends report a distinct maximized variant.
    let WindowBounds::Windowed(bounds) = window.window_bounds() else {
        return;
    };
    let mut geometry = settings::WindowGeometry::from_bounds(bounds);
    geometry.display_uuid = if query_display {
        window.display(cx).and_then(|display| display.uuid().ok())
    } else {
        settings::current(cx)
            .window_geometry
            .and_then(|saved| saved.display_uuid)
    };
    if geometry.is_valid() {
        settings::update(settings::SavePolicy::Debounced, cx, |settings| {
            settings.window_geometry = Some(geometry);
        });
    }
}

fn observe_main_window_geometry<T: 'static>(window: &mut gpui::Window, cx: &gpui::Context<T>) {
    cx.observe_window_bounds(window, |_, window, cx| {
        save_main_window_geometry(window, cx);
    })
    .detach();
}

fn open_main_window(
    state: gpui::Entity<state::AppState>,
    boot: EngineBootConfig,
    cx: &mut App,
) -> gpui::WindowHandle<shell::Shell> {
    let (bounds, display_id) = restored_main_window_bounds(cx);
    let handle = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                display_id,
                // The shell fits its columns to the width (the sidebar, right
                // pane and Files drop out before the conversation's 300 pt), so
                // the window can tile into half of a small display.
                window_min_size: Some(size(px(640.), px(480.))),
                // `kind` is deliberately left at its default `WindowKind::Normal`
                // (gpui platform.rs WindowOptions::default), which on macOS maps
                // to `NSNormalWindowLevel` (gpui_macos window.rs) — same as zed's
                // main window. Nothing here raises the window level or touches
                // presentation options; the "menu bar never appears" symptom came
                // from the missing `set_menus` call (nil `NSApp.mainMenu`), not
                // from window kind/level, and `appears_transparent` only affects
                // the titlebar, not the menu bar.
                // macOS: frameless-inset chrome like the original Electron app
                // (`titleBarStyle: "hiddenInset"`, traffic lights at 14,15 —
                // feature-inventory §1.1). The strip is custom-drawn. Windows
                // still needs a native title for taskbar previews and Alt+Tab. On
                // Linux/Windows `appears_transparent` hides the system titlebar
                // for our custom-drawn chrome; harmless where unsupported.
                titlebar: Some(TitlebarOptions {
                    title: cfg!(target_os = "windows").then(|| "Halterio".into()),
                    appears_transparent: true,
                    // Native lights are 14px tall: top 14 → center 21, matching
                    // the 38px titlebar row with 4px top-only content padding.
                    traffic_light_position: Some(gpui::point(px(14.), px(14.))),
                }),
                // Our own titlebar strip drags the window (WindowControlArea::
                // Drag + start_window_move) — mark the content view app-owned
                // so AppKit neither dead-zones the strip nor delays clicks.
                app_owns_titlebar_drag: true,
                // Linux: request client-side decorations — halterio draws its own
                // unified titlebar and (under CSD) its own caption buttons
                // (shell.rs `render_linux_caption_controls`). Leaving this unset
                // requests SERVER decorations, which stacked a compositor
                // titlebar on top of the app's chrome under sway/KDE, while
                // compositors without SSD support (GNOME) went client-side
                // anyway — frameless, and before the shell drew caption buttons,
                // with no window controls at all. The compositor can still
                // override via xdg-decoration negotiation; the shell re-resolves
                // what to draw every frame.
                window_decorations: cfg!(target_os = "linux")
                    .then_some(gpui::WindowDecorations::Client),
                // Frosted shell (macOS): blur the desktop behind the window; the
                // shell paints its frost surface translucent so the sidebar reads
                // as glass (shell.rs root). Elsewhere blur support is compositor
                // roulette — stay opaque.
                // One source of truth with the re-apply loop in `appearance::apply`
                // — if these two ever disagree, vibrancy dies on the first theme
                // change and never comes back.
                window_background: theme::Theme::of(cx).window_background_appearance(),
                app_id: Some("halterio".into()),
                ..Default::default()
            },
            move |window, cx| {
                window.set_rem_size(px(typography::font_size(cx).pixels()));
                // React to the user flipping macOS between light and dark. Detached:
                // the subscription lives as long as the window does, and the window
                // owns nothing that would drop it early.
                appearance::observe_window(window, cx).detach();
                let shell = cx.new(|cx| {
                    observe_main_window_geometry(window, cx);
                    shell::Shell::new(state, boot, cx)
                });
                save_main_window_geometry(window, cx);
                let weak_shell = shell.downgrade();
                window.on_window_should_close(cx, move |window, cx| {
                    let should_close = weak_shell
                        .update(cx, |shell, cx| shell.prepare_window_close(cx))
                        .unwrap_or(true);
                    if should_close {
                        save_window_geometry(window, false, cx);
                        settings::flush(cx);
                    }
                    should_close
                });
                shell
            },
        )
        .expect("failed to open window");
    // Belt and braces: assert the blur once the window actually exists. The
    // `WindowOptions` value is applied during creation, before the view is
    // attached; re-pushing it here means a window is never left opaque.
    appearance::reapply_window_background(cx);
    handle
}

