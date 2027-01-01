//! Isolated native sidebar review fixture. HALTERIO_SIDEBAR_COMPACT / HALTERIO_SIMPLE_UI / HALTERIO_SIDEBAR_HIDE_LABEL select layout;
//! HALTERIO_SIDEBAR_BY_PROJECT groups by project, with a remote clone of the local repository; HALTERIO_SIDEBAR_IN_ONE_LIST
//! keeps one list; otherwise rows group by attention.
//! HALTERIO_SIDEBAR_USAGE seeds agent accounts for the footer's usage card (HALTERIO_OPEN_USAGE opens it).
//! HALTERIO_SIDEBAR_CUSTOM_ICON gives the API server project a chosen glyph (Settings → Projects).
//! HALTERIO_SIDEBAR_SEARCH=<query> opens the project filter with a search.
//! HALTERIO_SIDEBAR_FILTER=empty|settled filters to a project with no sessions or only a settled one.
//! HALTERIO_SIDEBAR_CANVAS opens the new-session canvas instead of a session (=no-project with "Don't work in a project" picked: no explorer toggle).
//! HALTERIO_SIDEBAR_QUEUE_NOTICE (with CANVAS) targets an offline remote project.
//! HALTERIO_SIDEBAR_THEME=<variant id> picks the theme (e.g. halterio-night); HALTERIO_PALETTE_LIGHT the light appearance.
//! HALTERIO_SIDEBAR_SURFACE=frosted|opaque overrides the theme's own surface; HALTERIO_SIDEBAR_ACCENT=<preset> (e.g. violet) the accent.
//! HALTERIO_OPEN_QOL=shortcuts|open-in|notifications|general opens the shortcut sheet, the chat menu's Open in submenu, Settings → Notifications or Settings → General.
//! HALTERIO_SIDEBAR_AGENT_UPDATES seeds the footer's agent-update pill (=3 adds a third agent; HALTERIO_OPEN_AGENT_UPDATES opens its menu).
//! HALTERIO_SIDEBAR_SNOOZE snoozes two sessions and opens the Snoozed shelf (=menu also opens a session menu's Snooze page).
//! HALTERIO_SIDEBAR_SNOOZE_PICK opens chat-4's Pick a time page at its default (=past: today at midnight, refused; =bulk: for three selected sessions, in 3 days at 14:30).
//! HALTERIO_SIDEBAR_WORKING turns on the Working section with three sessions running, one of them pinned (=open opens the shelf).
//! HALTERIO_SIDEBAR_SETTLED opens the Settled section (=full fills a page to exercise the dock at short heights).
//! HALTERIO_SIDEBAR_SCROLL_SHELVES captures the bottom of the dock on short windows.
//! HALTERIO_SIDEBAR_TABS opens four session tabs in the titlebar (=many opens twelve, =menu opens the second tab's menu).
//! HALTERIO_SIDEBAR_PROJECTS shows the Projects sidebar, with a project without sessions, one on an offline computer and a session outside any project
//! (=hide-empty with Empty projects off, =menu with the API server project's menu open, =view-menu with ⋯ → Sidebar open; =sessions-menu opens that menu in the Sessions sidebar).
//! HALTERIO_SIDEBAR_UNDO shows the toast that undoes a settle (it pauses while the window is inactive).
//! HALTERIO_SIDEBAR_BACKGROUND_SEND (with CANVAS) shows the canvas after ⌘↩: an empty composer and the new session running in the sidebar.
//! HALTERIO_SIDEBAR_REGENERATE dims a row waiting for its new title and shows the toast that undoes one.
//! HALTERIO_FIXTURE_WRITING=custom|default (with HALTERIO_OPEN_QOL=general) seeds Settings → General → Commit and PR writing.
//! HALTERIO_SIDEBAR_REPORT=empty|issue|email|logs|opened opens "Report a problem" in that state.
//! HALTERIO_SIDEBAR_COMMIT=drafting|drafted|running|error|partial|detached opens the Changes pane's commit dialog (Q9) in that state.
//! HALTERIO_SIDEBAR_MENU=<chat id> opens that session's menu.
//! HALTERIO_SIDEBAR_EXPORT=dialog|zip|done|missing opens the open session's Export dialog (Markdown or ZIP picked) or shows the toast an export ends with (IM7).
//! HALTERIO_SIDEBAR_SELECT selects three sessions (=menu also opens their menu).
//! HALTERIO_SIDEBAR_SERVERS gives the open session’s project four running dev servers (its session card’s Servers section): this session’s, another session’s, a test run’s and one from a terminal.
//! HALTERIO_SIDEBAR_PULL_REQUESTS attaches pull requests to sessions: chat-5 and the open session (its session card shows them).
//! HALTERIO_SIDEBAR_AUTO_FIX=off|on|waiting|fixing|paused does too, and sets "Fix failing checks" on the open session's open pull request (IM4).
//! HALTERIO_SIDEBAR_SIDE_CHATS gives the open session agent-started side chats (running, blocked, failed, finished; three in their own worktrees) and chat-3 a running one (=open opens the blocked one as its banner would; =remote runs two of the open session's on Build server, as Mesh does, and its transcript holds the create_chat that started one).
//! HALTERIO_SIDEBAR_HIVE puts three bugs in the Hive, one with a crew of five (=dialog opens New bug, =projects with its projects menu open,
//! =multiple with "Select multiple" on and everything ticked, =edit edits the first bug, =collapsed folds the section, =greeting opens a new
//! bug that has no messages yet, =setup one running its kickoff ("Setting up Mobile…"), =overview the first bug with its Overview pane (one crew session on Studio),
//! =file with its notes open in that pane, =playbook with its "release" playbook open there (H17), =rules with its RULES.md open (with Edit), =edit-rules with it open in the editor with a rule added (=edit-rules-conflict as when the lead wrote it meanwhile), =crew-menu with a running crew row's menu open, =starting a new Cloud bug opened while its Cloud computer starts; HALTERIO_SIDEBAR_HIVE_MENU_AT=x,y places that menu,
//! =done that Overview with seven settled crew (H9: five in its Done block, then "Show 2 more"),
//! =move a session's menu on its "Move to the Hive" page, =mention the open session's composer with `@ch` typed: its list's "Hive" group with Checkout (H16; =mention-chip with Checkout's chip picked),
//! =handed the toast after a message went to Checkout, with "Move this session to Checkout’s crew"). HALTERIO_SIDEBAR_HIVE_CLOUD turns Halterio Cloud on with GitHub connected: the menu lists repositories too.
//! HALTERIO_SIDEBAR_BUG_MENU (with HALTERIO_SIDEBAR_HIVE) opens the first bug's own menu (=quiet with its pull request news turned off;
//! =tidy with its notes tidy-up on and its timers known, so it offers "Look around on weekday mornings…", H14).
//! HALTERIO_SIDEBAR_HIVE=tidied opens Checkout's Overview with its NOTES.md tidied last night, 18 KB → 7 KB (H14); =tidied-diff with its notes open and the tidy-up's changes shown.
//! HALTERIO_SIDEBAR_HIVE_PAUSED (with HALTERIO_SIDEBAR_HIVE) pauses Triage with three things waiting (=first pauses Checkout with two,
//! its Overview's Resume card with HIVE=overview; =all pauses all three). HALTERIO_SIDEBAR_HIVE_MENU=section opens the section's menu ("Pause the Hive").
//! HALTERIO_SIDEBAR_HIVE_AWAY (with HALTERIO_SIDEBAR_HIVE) puts Triage on Studio, offline with a message waiting, and Keep PRs green on an asleep Cloud computer with a crew report waiting.
//! With HALTERIO_SIDEBAR_HIVE the first bug has a purpose (H6): its Overview's header and Edit… show it.
//! HALTERIO_SIDEBAR_HIVE=filter filters the sidebar to the API server project, which Triage lists as another of its projects.
//! HALTERIO_SIDEBAR_HIVE=jump shows the jump shortcuts' chips as while their modifier is held: the Hive's rows wear the first ones.
//! HALTERIO_SIDEBAR_HIVE=connect opens the projects menu with Halterio Cloud on and GitHub not connected ("Connect GitHub").
//! HALTERIO_SIDEBAR_HIVE=proposal opens Checkout with a card proposing a new bug, "Release notes" (a bug may propose a bug); =proposal-dialog opens New bug from it, filled in; =proposal-made after the person made it ("Open Release notes").
//! HALTERIO_SIDEBAR_HIVE=templates opens New bug with two templates of the person's own above Halterio's (H18); =template with "Pull request review" picked, =own-template with one of their own.
//! =edit-color edits the first bug, which wears a colour of its own; =save-template opens "Save as template…" for it with a rule left out; =starters opens a new bug after its first
//! reply, with its template's starters under it. HALTERIO_FIXTURE_SIZE=640x480 is the smallest window for all of these, HALTERIO_PALETTE_LIGHT their light look.
//! HALTERIO_SIDEBAR_HIVE=schedule opens Checkout's Overview with three timers in its Schedule (H8): one on, done last time, one off, one paused; =schedule-empty with none.
//! HALTERIO_SIDEBAR_HIVE=outcome…, needs…, talk, settings and page… (H18 to H21) are listed in sidebar-fixture/hive_scenes.rs.
//! HALTERIO_SIDEBAR_HIVE_DIGEST adds what the bugs' digests say needs the person: two lines on Checkout (one names its blocked crew session),
//! one on Keep PRs green, and Triage waiting on its own question. Checkout's first line and Keep PRs green's offer answers (H10, buttons in the Overview).
//! HALTERIO_SIDEBAR_HIVE_THREADS (with HALTERIO_SIDEBAR_HIVE) gives Checkout two other conversations (H13): "Release notes for 0.9" (running, with a crew session "Changelog draft")
//! and "Morning check" (waiting on an answer); with HIVE_DIGEST one of Checkout's lines comes from "Morning check"; HALTERIO_SIDEBAR_BUG_MENU then offers "New conversation".
//! =empty opens a conversation with no messages yet (its greeting).
//! HALTERIO_SIDEBAR_HIVE_ANSWERED (with HIVE=overview and HIVE_DIGEST) marks Checkout's first line answered "Page me" (=asking has Checkout wait on its own question instead; =long gives that line three long answers, unanswered).
//! HALTERIO_FIXTURE_SIZE=WxH sizes the window (default 1100x800).
//! HALTERIO_SIDEBAR_WIDTH=<px> sets the sidebar's width (default 310; the app allows 242 at the narrowest).
//! HALTERIO_SIDEBAR_RUNNING runs the open session too, with a short transcript under its working line (=sending: the
//! reply's send is still on its way, so the line says "Sending…").
//! HALTERIO_SIDEBAR_BOOT keeps the engine connecting, so the window shows the boot splash.
//! HALTERIO_SIDEBAR_AGENTS=<n> makes n agents ready on this computer (the model picker's rail); HALTERIO_SIDEBAR_DRAFT=<text> types into the composer (the send plate).
//! HALTERIO_SIDEBAR_UNSENT leaves unsent text in chat-2 (running), chat-3 (done), chat-7 (settled), chat-8 and the open session, which wears no marker (DAN-105); =<ids> picks the sessions (comma-separated).
//! HALTERIO_SIDEBAR_CANVAS=empty shows the canvas with no sessions at all (no summary line).
//! HALTERIO_SIDEBAR_CUSTOMIZATION=<path to an init.luau> runs that file as a customization in the real window (docs/customizations.md): rows, the title and the
//! new-session heading it replaces, the parts it hides, with the pictures beside the file.
//! HALTERIO_SIDEBAR_CUSTOMIZATION_PAGE (with CUSTOMIZATION) opens the page that customization adds to the sidebar's navigation (`halterio.page`).
//! HALTERIO_SIDEBAR_CUSTOMIZATION_FIX shows what "Fix with an agent" opens for a customization an update broke: a new session with the request in the message box.
//! HALTERIO_SIDEBAR_CANVAS=first-run shows a fresh install: no projects and no sessions (Add a project / Start without a project).
//! `--capture <dir>` saves `sidebar.png` there (after the transcript arrives) and quits; works with the screen locked.
use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
use halterio_ui::*;

#[path = "sidebar-fixture/hive_scenes.rs"]
mod hive_scenes;

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    let capture = std::env::args().skip_while(|arg| arg != "--capture").nth(1).map(std::path::PathBuf::from);
    let running = std::env::var("HALTERIO_SIDEBAR_RUNNING").ok();
    gpui_platform::application().with_assets(icons::Assets).run(move |cx| {
        gpui_tokio::init(cx); halterio_editor::init(cx);
        let mut settings = settings::UiSettings::default();
        settings.sidebar_show_branch = true;
        settings.sidebar_compact = std::env::var_os("HALTERIO_SIDEBAR_COMPACT").is_some();
        if std::env::var_os("HALTERIO_SIMPLE_UI").is_some() {
            // As ⋯ → Show → Simpler interface does: the nav rows it hides.
            settings.simple_ui = true;
            for key in ["new-session", "automations"] {
                if settings.sidebar_hidden_items.insert(key.into()) {
                    settings.simple_ui_hid.insert(key.into());
                }
            }
        }
        settings.sidebar_show_project_label = std::env::var_os("HALTERIO_SIDEBAR_HIDE_LABEL").is_none();
        let by_project = std::env::var_os("HALTERIO_SIDEBAR_BY_PROJECT").is_some();
        settings.sidebar_organization = if by_project { settings::SidebarOrganization::ByProject } else if std::env::var_os("HALTERIO_SIDEBAR_IN_ONE_LIST").is_some() { settings::SidebarOrganization::InOneList } else { settings::SidebarOrganization::ByAttention };
        settings.sidebar_working_section = std::env::var_os("HALTERIO_SIDEBAR_WORKING").is_some();
        let projects = std::env::var("HALTERIO_SIDEBAR_PROJECTS").ok();
        let filter = std::env::var("HALTERIO_SIDEBAR_FILTER").ok();
        if filter.is_some() { settings.space_filter = Some("docs".into()); }
        if projects.as_deref().is_some_and(|what| what != "sessions-menu") { settings.sidebar_view = settings::SidebarView::Projects; }
        settings.sidebar_projects_show_empty = projects.as_deref() != Some("hide-empty");
        let tabs = std::env::var("HALTERIO_SIDEBAR_TABS").ok();
        if let Some(what) = tabs.as_deref() {
            let ids: &[&str] = if what == "many" { &["chat-0", "chat-1", "chat-2", "chat-3", "browser-fixture", "chat-4", "chat-5", "chat-6", "chat-7", "chat-loose", "chat-3", ""] } else { &["browser-fixture", "chat-2", "chat-5", "chat-4"] };
            settings.session_tabs = ids.iter().map(|id| id.to_string()).collect();
            settings.session_tab_active = Some("browser-fixture".into());
        }
        settings.sidebar_width = std::env::var("HALTERIO_SIDEBAR_WIDTH").ok().and_then(|w| w.parse().ok()).unwrap_or(310.0);
        settings.sidebar_pins_mut("local".into()).extend(["chat-0".into(), "chat-1".into()]);
        let project_path = data.join("fieldnotes");
        std::fs::create_dir_all(project_path.join("public")).unwrap();
        std::fs::write(project_path.join("public/favicon.svg"), r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><rect x="1" y="1" width="22" height="22" rx="6" fill="#668cf5"/><path d="M7 6h11v3h-8v3h6v3h-6v4H7Z" fill="white"/></svg>"##).unwrap();
        if let Ok(id) = std::env::var("HALTERIO_SIDEBAR_THEME") {
            settings.theme_selection.set_variant(halterio_theme::Appearance::Dark, id.clone());
            settings.theme_selection.set_variant(halterio_theme::Appearance::Light, id);
        }
        settings.surface = match std::env::var("HALTERIO_SIDEBAR_SURFACE").as_deref() { Ok("frosted") => halterio_theme::SurfacePreference::Frosted, Ok("opaque") => halterio_theme::SurfacePreference::Opaque, _ => halterio_theme::SurfacePreference::ThemeDefault };
        if let Ok(accent) = std::env::var("HALTERIO_SIDEBAR_ACCENT") {
            let preset = halterio_theme::AccentPreset::ALL.into_iter().find(|p| p.label().eq_ignore_ascii_case(&accent)).expect("HALTERIO_SIDEBAR_ACCENT names an accent preset");
            settings.accent = halterio_theme::AccentSelection::Preset(preset);
        }
        settings.save(&data).unwrap();
        settings::init(settings.clone(), data.clone(), cx);
        if std::env::var_os("HALTERIO_SIDEBAR_CUSTOM_ICON").is_some() { project_icon_overrides::set_glyph("backend", "terminal", Some(5), cx).unwrap(); }
        let fonts = typography::register_fonts(cx);
        typography::init(settings.ui_font_family.clone(), settings.ui_font_size, settings.terminal_font_family.clone(), settings.terminal_font_size, settings.code_font_family.clone(), settings.code_font_size, fonts, cx);
        theme_library::init(data.clone(), cx);
        appearance::init(if std::env::var_os("HALTERIO_PALETTE_LIGHT").is_some() { appearance::AppearanceMode::Light } else { appearance::AppearanceMode::Dark }, settings.theme_selection, settings.accent, settings.surface, cx);
        history::init(settings.git_history_columns, settings.git_history_column_widths,
            settings.git_history_column_order, settings.git_history_author_display, cx);
        composer::init(cx, settings.composer_send_behavior); terminal::panel::init(cx); app_menus::init(cx);
        let state = cx.new(|_| {
            let mut s = state::AppState::new();
            s.connection = if std::env::var_os("HALTERIO_SIDEBAR_BOOT").is_some() { halterio_proto::view::ConnectionStatus::Connecting } else { halterio_proto::view::ConnectionStatus::Ready };
            s.workspace_scope = Some(halterio_proto::WorkspaceScope::Local);
            if std::env::var_os("HALTERIO_SIDEBAR_ACCOUNT").is_some() {
                s.workspace_scope = Some(halterio_proto::WorkspaceScope::Synced);
                s.auth = Some(halterio_proto::AuthState::SignedIn {
                    user: halterio_proto::UserProfile { id: "fixture-user".into(), email: "alex@example.test".into(), name: Some("Alex".into()) },
                    org_id: Some("fixture-org".into()),
                });
            }
            s.local_device_id = Some("local".into());
            s.devices = vec![serde_json::from_value(serde_json::json!({"id":"local","name":"This device","platform":std::env::consts::OS,"lastSeenAt":null})).unwrap()];
            s.selected_chat = (std::env::var_os("HALTERIO_SIDEBAR_CANVAS").is_none()).then(|| "browser-fixture".into()); s.selected_space = Some("project".into());
            if std::env::var("HALTERIO_SIDEBAR_CANVAS").is_ok_and(|what| what == "no-project") { s.selected_space = None; s.no_project = true; }
            s.auto_selected = true; s.chats_synced = true; s.spaces_synced = true;
            s.spaces = vec![serde_json::from_value(serde_json::json!({"id":"project","deviceId":"local","path":project_path,"createdAt":"2026-09-08T00:00:00Z"})).unwrap()];
            s.chats = vec![serde_json::from_value(serde_json::json!({"id":"browser-fixture","deviceId":"local","spaceId":"project","cwd":project_path,"title":"Build the Fieldnotes workspace","archived":false,"createdAt":"2026-09-08T00:00:00Z","config":{"harness":"claude-code","model":"claude-sonnet-4-6","reasoning":null,"sandbox":"workspace-write"}})).unwrap()];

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
                chat.checkout_id = Some(format!("checkout-{ix}"));
                s.chats.push(chat);
            }
            s.devices.push(serde_json::from_value(serde_json::json!({"id":"remote","name":"Build server","platform":"linux","lastSeenAt":chrono::Utc::now()})).unwrap());
            s.spaces.push(serde_json::from_value(serde_json::json!({"id":"backend","deviceId":"remote","name":"API server","path":"/projects/backend","createdAt":chrono::Utc::now()})).unwrap());
            for ix in [2, 3, 5, 7, 8] {
                s.chats[ix].device_id = "remote".into();
                s.chats[ix].space_id = Some("backend".into());
            }
            for ix in [1, 2, 4, 8] {
                let chat = s.chats[ix].clone();
                let source = chat.source_context.as_ref().unwrap();
                s.fixture_sidebar_change_request(halterio_proto::CheckoutChangeRequestStatus {
                    checkout_id: source.checkout_id.clone(), device_id: chat.device_id.clone(), cwd: source.repo_root.clone(), branch: source.branch.clone(), updated_at: chrono::Utc::now(),
                    change_request: Some(halterio_proto::ChangeRequestSummary { provider: "github".into(), number: 412 + ix as u64, title: chat.title.clone().unwrap(), url: "https://github.com/zobeli-dev/halterio/pull/412".into(), state: halterio_proto::ChangeRequestState::Open, base_ref: "main".into(), head_ref: source.branch.clone() }),
                });
            }
            if by_project {
                s.spaces[0].repository_id = Some("github.com/acme/fieldnotes".into());
                s.spaces.push(serde_json::from_value(serde_json::json!({"id":"fieldnotes-remote","deviceId":"remote","path":"/projects/fieldnotes","repositoryId":"github.com/acme/fieldnotes","createdAt":chrono::Utc::now()})).unwrap());
                for ix in [3, 7] {
                    s.chats[ix].space_id = Some("fieldnotes-remote".into());
                }
            }
            s.chats[4].last_message_at = Some(chrono::Utc::now());
            // Live statuses: chat-2 runs, chat-5 waits on the user.
            let more_running: &[(&str, &str)] = if std::env::var_os("HALTERIO_SIDEBAR_WORKING").is_some() { &[("chat-0", "working"), ("chat-6", "working")] } else { &[] };
            let open_running: &[(&str, &str)] = if running.as_deref().is_some_and(|what| what != "sending") { &[("browser-fixture", "working")] } else { &[] };
            for (chat, status) in [("chat-2", "working"), ("chat-5", "awaitingInput")].iter().chain(more_running).chain(open_running).copied() {
                let device = s.chats.iter().find(|c| c.id == chat).unwrap().device_id.clone();
                s.sessions.push(serde_json::from_value(serde_json::json!({"chatId":chat,"deviceId":device,"status":status,"startedAt":chrono::Utc::now(),"updatedAt":chrono::Utc::now()})).unwrap());
            }
            s.chats[8].archived = true;
            if projects.is_some() || filter.is_some() {
                s.spaces.push(serde_json::from_value(serde_json::json!({"id":"docs","deviceId":"local","path":"/Users/alex/docs-site","createdAt":"2026-10-01T00:00:00Z"})).unwrap());
            }
            if filter.as_deref() == Some("settled") {
                s.chats[8].space_id = Some("docs".into());
                s.chats[8].device_id = "local".into();
            }
            if projects.is_some() {
                s.devices.push(serde_json::from_value(serde_json::json!({"id":"boat","name":"Boat","platform":"linux","lastSeenAt":"2026-11-01T00:00:00Z"})).unwrap());
                s.spaces.push(serde_json::from_value(serde_json::json!({"id":"mobile","deviceId":"boat","path":"/home/alex/mobile","createdAt":"2026-10-20T00:00:00Z"})).unwrap());
                let mut loose = s.chats[1].clone();
                loose.id = "chat-loose".into();
                loose.space_id = None;
                loose.title = Some("Draft release notes for 0.9.3".into());
                loose.branch = None;
                loose.source_context = None;
                s.chats.push(loose);
            }
            // Phase 7 O4: side chats an agent started. The open session's
            // blocked one lifts it into Needs you; its lanes card lists them.
            if std::env::var_os("HALTERIO_SIDEBAR_SIDE_CHATS").is_some() {
                let parent = s.chats[0].clone();
                let children: [(&str, &str, &str, Option<&str>, &str, Option<&str>); 6] = [
                    ("side-tests", "browser-fixture", "Fix the flaky upload test", Some("halterio/swift-meadow"), "claude-code", Some("working")),
                    ("side-schema", "browser-fixture", "Migrate the notes schema", Some("halterio/quiet-river"), "codex", Some("awaitingInput")),
                    ("side-lint", "browser-fixture", "Lint the editor package", Some("halterio/amber-fern"), "cursor", Some("errored")),
                    ("side-docs", "browser-fixture", "Document the sync API", None, "claude-code", None),
                    ("side-review", "browser-fixture", "Review the palette PR", None, "claude-code", Some("idle")),
                    ("side-deploy", "chat-3", "Check the deploy logs", None, "codex", Some("working")),
                ];
                for (ix, (id, parent_id, title, branch, harness, status)) in children.into_iter().enumerate() {
                    let mut chat = parent.clone();
                    chat.id = id.into();
                    chat.parent_chat_id = Some(parent_id.into());
                    chat.title = Some(title.into());
                    chat.config.as_mut().unwrap().harness = serde_json::from_value(serde_json::json!(harness)).unwrap();
                    chat.source_context = branch.map(|branch| halterio_proto::ConversationSourceContext {
                        checkout_id: format!("{id}-checkout"), repo_root: "/tmp/fieldnotes".into(),
                        cwd: format!("/tmp/worktrees/{id}"), branch: branch.into(),
                        head_sha: None, observed_at: chrono::Utc::now(),
                    });
                    chat.created_at = chrono::Utc::now() - chrono::Duration::minutes(12 - ix as i64);
                    // Finished and not seen yet: a Done pill.
                    chat.last_message_at = Some(chat.created_at);
                    chat.last_seen_at = (!matches!(id, "side-docs" | "side-lint")).then_some(chat.created_at);
                    // Mesh M4: side chats on another computer say where they run.
                    if std::env::var("HALTERIO_SIDEBAR_SIDE_CHATS").as_deref() == Ok("remote") && matches!(id, "side-tests" | "side-docs") { chat.device_id = "remote".into(); }
                    let device = chat.device_id.clone();
                    s.chats.push(chat);
                    if let Some(status) = status {
                        s.sessions.push(serde_json::from_value(serde_json::json!({"chatId":id,"deviceId":device,"status":status,"startedAt":chrono::Utc::now(),"updatedAt":chrono::Utc::now()})).unwrap());
                    }
                }
            }
            // The Hive (docs/design/hive.md): three bugs, one with a crew of
            // five; =greeting adds one with no messages yet and opens it.
            if let Ok(what) = std::env::var("HALTERIO_SIDEBAR_HIVE") {
                let base = s.chats[0].clone();
                let now = chrono::Utc::now();
                let rows: &[(&str, Option<&str>, &str, Option<&str>, i64, Option<&str>)] = &[
                    ("hive-checkout", None, "Checkout", Some("Split the spec into four pull requests"), 4, Some("working")),
                    ("crew-webhook", Some("hive-checkout"), "Stripe webhook retries", None, 3, Some("awaitingInput")),
                    ("crew-totals", Some("hive-checkout"), "Cart totals API", None, 6, Some("working")),
                    ("crew-drawer", Some("hive-checkout"), "Cart drawer UI", None, 9, Some("working")),
                    ("crew-coupons", Some("hive-checkout"), "Coupon codes", None, 30, None),
                    ("crew-tax", Some("hive-checkout"), "Tax rounding", None, 50, None),
                    ("hive-triage", None, "Triage", Some("Nothing new since this morning"), 64, None),
                    ("hive-green", None, "Keep PRs green", Some("Re-ran ui-tests on #281"), 190, Some("working")),
                ];
                for (id, parent, title, preview, minutes, status) in rows.iter().copied() {
                    let mut chat = base.clone();
                    chat.id = id.into();
                    chat.parent_chat_id = parent.map(Into::into);
                    chat.title = Some(title.into());
                    chat.last_message_preview = preview.map(Into::into);
                    chat.created_at = now - chrono::Duration::days(3);
                    chat.last_message_at = Some(now - chrono::Duration::minutes(minutes));
                    chat.last_seen_at = chat.last_message_at;
                    s.chats.push(chat);
                    if let Some(status) = status {
                        s.sessions.push(serde_json::from_value(serde_json::json!({"chatId":id,"deviceId":"local","status":status,"startedAt":now,"updatedAt":now})).unwrap());
                    }
                }
                // =overview: Cart drawer UI runs on Studio, so the first card reads "Lives on this computer · crew on this computer and Studio".
                if what == "overview" {
                    s.devices.push(serde_json::from_value(serde_json::json!({"id":"studio","name":"Studio","platform":"macos","lastSeenAt":now})).unwrap());
                    if let Some(chat) = s.chats.iter_mut().find(|chat| chat.id == "crew-drawer") { chat.device_id = "studio".into(); }
                    if let Some(session) = s.sessions.iter_mut().find(|session| session.chat_id == "crew-drawer") { session.device_id = "studio".into(); }
                }
                // HALTERIO_SIDEBAR_HIVE_AWAY: Triage on Studio, offline for an hour with a message waiting; Keep PRs green on the account's only Cloud computer, asleep, with one crew report waiting.
                if std::env::var_os("HALTERIO_SIDEBAR_HIVE_AWAY").is_some() {
                    let hour_ago = now - chrono::Duration::hours(1);
                    match s.devices.iter_mut().find(|device| device.id == "studio") { Some(device) => device.last_seen_at = Some(hour_ago), None => s.devices.push(serde_json::from_value(serde_json::json!({"id":"studio","name":"Studio","platform":"macos","lastSeenAt":hour_ago})).unwrap()) }
                    s.cloud_computer_devices.insert("cloud-box".into(), "Cloud computer".into());
                    s.connectivity.state = halterio_proto::ConnectivityState::Connected;
                    for chat in s.chats.iter_mut() { match chat.id.as_str() { "hive-triage" => chat.device_id = "studio".into(), "hive-green" => chat.device_id = "cloud-box".into(), _ => {} } }
                    for session in s.sessions.iter_mut().filter(|session| session.chat_id == "hive-green") { session.device_id = "cloud-box".into(); }
                    let mut chat = base.clone();
                    chat.id = "crew-green-ci".into();
                    chat.parent_chat_id = Some("hive-green".into());
                    chat.title = Some("Re-run ui-tests".into());
                    chat.created_at = now - chrono::Duration::days(1);
                    chat.last_message_at = Some(now - chrono::Duration::minutes(20));
                    s.chats.push(chat);
                    s.begin_pending_send("hive-triage", "fixture-away", now);
                }
                // =done (H9): Coupon codes and Tax rounding settled, with five more settled crew, so the Overview's Done block shows "Show 2 more".
                if what == "done" {
                    for chat in s.chats.iter_mut().filter(|chat| matches!(chat.id.as_str(), "crew-coupons" | "crew-tax")) { chat.archived = true; }
                    for (ix, title) in ["Login rate limit", "Receipt emails", "Refund flow copy", "Currency rounding", "Old cart cleanup"].into_iter().enumerate() {
                        let mut chat = base.clone();
                        chat.id = format!("crew-done-{ix}");
                        chat.parent_chat_id = Some("hive-checkout".into());
                        chat.title = Some(title.into());
                        chat.archived = true;
                        chat.created_at = now - chrono::Duration::days(3);
                        chat.last_message_at = Some(now - chrono::Duration::hours(3 + 5 * ix as i64));
                        s.chats.push(chat);
                    }
                }
                let bug = |id: &str, species: &str, days: i64| -> halterio_proto::hive::HiveBug { serde_json::from_value(serde_json::json!({"sessionId":id,"species":species,"createdAt":now - chrono::Duration::days(days)})).unwrap() };
                s.sidebar_preferences.hive = vec![bug("hive-checkout", "ant", 3), bug("hive-triage", "bee", 2), bug("hive-green", "firefly", 1)];
                // H6: what the first bug is for.
                s.sidebar_preferences.hive[0].purpose = Some("The new checkout: cart, totals, payment and the confirmation page".into());
                // H4: the first bug's pull request news turned off.
                if std::env::var("HALTERIO_SIDEBAR_BUG_MENU").as_deref() == Ok("quiet") { s.sidebar_preferences.hive[0].pull_request_news = false; }
                if std::env::var("HALTERIO_SIDEBAR_BUG_MENU").as_deref() == Ok("tidy") { s.sidebar_preferences.hive[0].tidy_notes = true; }
                // H11: Triage paused with three things waiting (=first: Checkout with two; =all: all three, Keep PRs green with none).
                if let Ok(paused) = std::env::var("HALTERIO_SIDEBAR_HIVE_PAUSED") { let picked: &[(usize, u32)] = match paused.as_str() { "first" => &[(0, 2)], "all" => &[(0, 2), (1, 3), (2, 0)], _ => &[(1, 3)] }; for (ix, held) in picked.iter().copied() { s.sidebar_preferences.hive[ix].paused = true; s.sidebar_preferences.hive[ix].held = held; } }
                // Halterio Cloud on, with GitHub connected: a new bug lives on the Cloud computer, and the menu lists repositories.
                // =filter: Triage works in the API server project too.
                if what == "filter" { s.sidebar_preferences.hive[1].space_ids = vec!["backend".into()]; }
                // H18: templates of the person's own, a colour on the first bug, and a new bug after its first words.
                if matches!(what.as_str(), "templates" | "own-template") { s.sidebar_preferences.hive_templates = own_templates(); }
                if what == "edit-color" { s.sidebar_preferences.hive[0].hue = Some(262); }
                if what == "starters" { s.selected_chat = Some("hive-green".into()); s.sidebar_preferences.hive[2].template = Some("pull-request-review".into()); s.sessions.retain(|session| session.chat_id != "hive-green"); }
                if std::env::var_os("HALTERIO_SIDEBAR_HIVE_CLOUD").is_some() || what == "connect" {
                    s.auth = Some(halterio_proto::AuthState::SignedIn { user: halterio_proto::UserProfile { id: "fixture-user".into(), email: "alex@example.test".into(), name: Some("Alex".into()) }, org_id: Some("fixture-org".into()) });
                    s.workspace_scope = Some(halterio_proto::WorkspaceScope::Synced);
                    s.cloud_status = Some(halterio_proto::CloudStatus { state: halterio_proto::CloudState::Ready, device_id: Some("cloud-acct".into()), available: true, provider: Some(halterio_proto::CloudProviderState::Connected), ..Default::default() });
                    s.spaces[0].github_repo = Some("acme/fieldnotes".into());
                    s.cloud_repos = Some([("acme/fieldnotes", 9), ("acme/fieldnotes-web", 8), ("acme/billing", 7), ("acme/design-system", 6), ("alex/dotfiles", 5), ("alex/alex.github.io", 4)].into_iter().map(|(name, pushed_at)| halterio_proto::GithubRepo { full_name: name.into(), clone_url: format!("https://github.com/{name}.git"), default_branch: "main".into(), private: true, description: None, pushed_at }).collect());
                    // =connect: Cloud is on, GitHub isn't connected.
                    if what == "connect" { s.cloud_repos = None; s.cloud_repos_error = Some("github_not_connected: Connect GitHub to start on your repositories.".into()); }
                }
                // What the digests say needs the person (HALTERIO_SIDEBAR_HIVE_DIGEST).
                if std::env::var_os("HALTERIO_SIDEBAR_HIVE_DIGEST").is_some() {
                    let needs = |id: &str, items: &[&str]| halterio_proto::hive::HiveNeeds { session_id: id.into(), items: items.iter().map(|item| (*item).to_owned()).collect(), updated_at: now, from: Vec::new(), snoozed: Vec::new() };
                    s.sidebar_preferences.hive_needs = vec![needs("hive-checkout", &["Stripe webhook retries: keep retrying three times, or page you after the first failure? [Retry three times | Page me]", "Approve the coupon codes pull request #412 so the cart drawer can build on it"]), needs("hive-green", &["Merge #281 once ui-tests are green again? [Merge it | Leave it to me]"])];
                    // H10: =long gives Checkout's first line three answers of 40 characters, to see them wrap.
                    if std::env::var("HALTERIO_SIDEBAR_HIVE_ANSWERED").as_deref() == Ok("long") { s.sidebar_preferences.hive_needs[0].items[0] = "Which retry policy should the webhook use? [Retry three times, then page the person | Retry forever with exponential backoff | Drop the event and log it as a warning]".into(); }
                    // H10: HALTERIO_SIDEBAR_HIVE_ANSWERED=asking has Checkout wait on its own question, so its buttons say "Answer its question first".
                    if std::env::var("HALTERIO_SIDEBAR_HIVE_ANSWERED").as_deref() == Ok("asking") { s.sessions.retain(|session| session.chat_id != "hive-checkout"); s.sessions.push(serde_json::from_value(serde_json::json!({"chatId":"hive-checkout","deviceId":"local","status":"awaitingInput","startedAt":now,"updatedAt":now})).unwrap()); }
                    s.sessions.push(serde_json::from_value(serde_json::json!({"chatId":"hive-triage","deviceId":"local","status":"awaitingInput","startedAt":now,"updatedAt":now})).unwrap());
                }
                // H18 to H21: outcomes, put-off lines and the Hive page.
                if hive_scenes::is(&what) { hive_scenes::arrange(&mut s, &what); }
                // H13: HALTERIO_SIDEBAR_HIVE_THREADS: Checkout's other conversations, a crew session of one, a need from the other, and this computer keeping them.
                if let Ok(threads) = std::env::var("HALTERIO_SIDEBAR_HIVE_THREADS") {
                    for (id, parent, title, minutes, status) in [("thread-release", None, Some("Release notes for 0.9"), 12, Some("working")), ("thread-morning", None, Some("Morning check"), 40, Some("awaitingInput")), ("crew-changelog", Some("thread-release"), Some("Changelog draft"), 8, Some("working")), ("thread-new", None, None, 0, None)] {
                        if id == "thread-new" && threads != "empty" { continue; }
                        let mut chat = base.clone(); chat.id = id.into(); chat.parent_chat_id = parent.map(Into::into); chat.title = title.map(Into::into); chat.last_message_preview = None; chat.created_at = now - chrono::Duration::minutes(minutes + 5); chat.last_message_at = (id != "thread-new").then(|| now - chrono::Duration::minutes(minutes)); chat.last_seen_at = chat.last_message_at; s.chats.push(chat);
                        if let Some(status) = status { s.sessions.push(serde_json::from_value(serde_json::json!({"chatId":id,"deviceId":"local","status":status,"startedAt":now,"updatedAt":now})).unwrap()); }
                    }
                    let thread = |id: &str, minutes: i64| halterio_proto::hive::HiveThread { session_id: id.into(), bug_id: "hive-checkout".into(), created_at: now - chrono::Duration::minutes(minutes) };
                    s.sidebar_preferences.hive_threads = vec![thread("thread-morning", 45), thread("thread-release", 17)];
                    if threads == "empty" { s.sidebar_preferences.hive_threads.push(thread("thread-new", 1)); }
                    if let Some(needs) = s.sidebar_preferences.hive_needs.iter_mut().find(|needs| needs.session_id == "hive-checkout") { needs.items.push("Pick the day for the 0.9 release: Thursday or Monday".into()); needs.from = vec!["hive-checkout".into(), "hive-checkout".into(), "thread-morning".into()]; }
                    if let Some(device) = s.devices.iter_mut().find(|device| device.id == "local") { device.capabilities.push(halterio_proto::capabilities::HIVE_THREADS_V1.into()); }
                }
                // =setup: a bug just made, running the kickoff Halterio sent it: no bubble, "Setting up Mobile…".
                if what == "setup" {
                    let mut chat = base.clone();
                    chat.id = "hive-new".into();
                    chat.title = Some("Mobile".into());
                    chat.created_at = now;
                    chat.last_message_at = Some(now);
                    chat.last_message_preview = Some(halterio_proto::hive::kickoff_prompt("Mobile"));
                    s.chats.push(chat);
                    s.sidebar_preferences.hive.push(bug("hive-new", "dragonfly", 0));
                    s.selected_chat = Some("hive-new".into());
                    s.sessions.push(serde_json::from_value(serde_json::json!({"chatId":"hive-new","deviceId":"local","status":"working","startedAt":now,"updatedAt":now})).unwrap());
                }
                // A bug proposes another bug: Checkout open, its card in the transcript; =proposal-made: the person made it since.
                if what.starts_with("proposal") { s.selected_chat = Some("hive-checkout".into()); if what == "proposal-made" { let mut chat = base.clone(); chat.id = "hive-release".into(); chat.title = Some("Release notes".into()); chat.created_at = now; s.chats.push(chat); s.sidebar_preferences.hive.push(bug("hive-release", "moth", 0)); } }
                if what == "greeting" {
                    let mut chat = base.clone();
                    chat.id = "hive-new".into();
                    chat.title = Some("Mobile".into());
                    chat.created_at = now;
                    s.chats.push(chat);
                    s.sidebar_preferences.hive.push(bug("hive-new", "dragonfly", 0));
                    s.selected_chat = Some("hive-new".into());
                }
            }
            if std::env::var_os("HALTERIO_SIDEBAR_SNOOZE").is_some() {
                let now = chrono::Utc::now().timestamp_millis();
                s.sidebar_preferences.snoozes = vec![
                    halterio_proto::snooze::SidebarSnooze { session_id: "chat-3".into(), until_ms: now + 3_600_000 },
                    halterio_proto::snooze::SidebarSnooze { session_id: "chat-6".into(), until_ms: now + 26 * 3_600_000 },
                ];
            }
            if std::env::var("HALTERIO_SIDEBAR_SETTLED").as_deref() == Ok("full") {
                for ix in 0..10 {
                    let mut settled = s.chats[8].clone();
                    settled.id = format!("settled-{ix}");
                    settled.title = Some(format!("Review release notes for 0.{}", 14 - ix));
                    settled.created_at -= chrono::Duration::days(ix + 1);
                    s.chats.push(settled);
                }
            }
            if running.as_deref() == Some("sending") { s.begin_pending_send("browser-fixture", "fixture-reply", chrono::Utc::now()); }
            if std::env::var("HALTERIO_SIDEBAR_CANVAS").is_ok_and(|what| what == "empty") { s.chats.clear(); s.sessions.clear(); }
            if std::env::var("HALTERIO_SIDEBAR_CANVAS").is_ok_and(|what| what == "first-run") { s.chats.clear(); s.sessions.clear(); s.spaces.clear(); s.selected_space = None; s.no_project = false; }
            if std::env::var_os("HALTERIO_SIDEBAR_BACKGROUND_SEND").is_some() {
                let mut chat = s.chats[0].clone();
                chat.id = "background-send".into();
                chat.title = Some("Fix the flaky login test".into());
                chat.created_at = chrono::Utc::now();
                s.chats.push(chat);
                s.begin_pending_send("background-send", "fixture-message", chrono::Utc::now());
            }
            // Canvas aimed at a remote project whose machine went quiet: the
            // composer's "will send once the connection recovers" caption.
            if std::env::var_os("HALTERIO_SIDEBAR_QUEUE_NOTICE").is_some() {
                s.selected_space = Some("backend".into());
                s.devices[1].last_seen_at = Some(chrono::Utc::now() - chrono::Duration::hours(1));
            }
            s
        });
        if std::env::var_os("HALTERIO_SIDEBAR_USAGE").is_some() {
            let resets = |hours: i64| chrono::Utc::now() + chrono::Duration::hours(hours);
            agent_usage::seed(serde_json::from_value(serde_json::json!({"accounts": [
                {"id":"claude","harness":"claude-code","email":"alex@example.test","planLabel":"Max","active":true,"switchable":true,
                 "usageWindows":[{"label":"Session","usedFraction":0.42,"resetsAt":resets(3)},{"label":"Week","usedFraction":0.18,"resetsAt":resets(90)}]},
                {"id":"codex","harness":"codex","email":"alex@work.test","planLabel":"Pro","active":true,"switchable":true,
                 "usageWindows":[{"label":"5h","usedFraction":0.86,"resetsAt":resets(2)},{"label":"Week","usedFraction":0.61,"resetsAt":resets(120)}]},
                {"id":"cursor","harness":"cursor","email":"alex@example.test","active":true,"switchable":true,"usageError":"Rate limited — retrying in 2m"}
            ], "warnings": []})).unwrap(), cx);
        }
        let boot = EngineBootConfig { data_dir: data, ipc_port: 0, edge_url: String::new(), edge_token: None, org_id: None, workos_client_id: None, default_harness: HarnessId::ClaudeCode };
        let window = cx.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(gpui::point(px(12.),px(30.)), {
                // HALTERIO_FIXTURE_SIZE=WxH, e.g. 640x520, for narrow and wide layouts.
                let (w, h) = std::env::var("HALTERIO_FIXTURE_SIZE").ok()
                    .and_then(|v| { let (w, h) = v.split_once('x')?; Some((w.parse().ok()?, h.parse().ok()?)) })
                    .unwrap_or((1100., 800.));
                size(px(w), px(h))
            }))),
            titlebar: Some(gpui::TitlebarOptions { title: None, appears_transparent: true, traffic_light_position: Some(gpui::point(px(14.),px(14.))) }),
            app_owns_titlebar_drag: true,
            // Same backdrop as the app window, or the frosted surface has nothing to blur.
            window_background: theme::Theme::of(cx).window_background_appearance(),
            ..Default::default()
        }, |window, cx| cx.new(|cx| {
            let mut shell = shell::Shell::new(state.clone(), boot, cx);
            if std::env::var_os("HALTERIO_SIDEBAR_AGENT_UPDATES").is_some() {
                let update = |harness: &str, installed: &str, latest: &str| serde_json::from_value(serde_json::json!({"harness":harness,"installedVersion":installed,"latestVersion":latest,"phase":"available","canApply":true})).unwrap();
                shell.fixture_harness_updates("local", { let mut rows = vec![update("codex", "0.163.0", "0.164.0"), update("claude-code", "2.1.4", "2.1.5")]; if std::env::var("HALTERIO_SIDEBAR_AGENT_UPDATES").as_deref() == Ok("3") { rows.push(update("cursor", "2026.10.01", "2026.10.20")); } rows }, std::env::var_os("HALTERIO_OPEN_AGENT_UPDATES").is_some());
            }
            if let Ok(what) = std::env::var("HALTERIO_SIDEBAR_SNOOZE") { shell.fixture_open_snooze((what == "menu").then(|| "chat-4".into()), cx); }
            if let Ok(what) = std::env::var("HALTERIO_SIDEBAR_SNOOZE_PICK") { match what.as_str() { "past" => shell.fixture_open_snooze_pick("chat-4".into(), Vec::new(), 0, 0, 0, cx), "bulk" => shell.fixture_open_snooze_pick("chat-2".into(), vec!["chat-2".into(), "chat-3".into(), "chat-5".into()], 3, 14, 30, cx), _ => shell.fixture_open_snooze_pick("chat-4".into(), Vec::new(), 1, 9, 0, cx) } }
            if std::env::var("HALTERIO_SIDEBAR_WORKING").as_deref() == Ok("open") { shell.fixture_open_working(cx); }
            if std::env::var_os("HALTERIO_SIDEBAR_SETTLED").is_some() { shell.fixture_open_settled(cx); }
            if tabs.as_deref() == Some("menu") { shell.fixture_open_session_tab_menu("chat-2".into(), gpui::point(px(900.0), px(36.0)), cx); }
            match projects.as_deref() { Some("menu") => shell.fixture_open_project_menu("backend".into(), gpui::point(px(230.0), px(470.0)), cx), Some("view-menu" | "sessions-menu") => shell.fixture_open_sidebar_view_menu(0, window, cx), _ => {} }
            if std::env::var_os("HALTERIO_SIDEBAR_UNDO").is_some() { shell.fixture_offer_undo("chat-2".into(), cx); }
            if std::env::var_os("HALTERIO_SIDEBAR_REGENERATE").is_some() { shell.fixture_regenerate_title("chat-3".into(), "chat-2".into(), cx); }
            if let Ok(what) = std::env::var("HALTERIO_SIDEBAR_REPORT") { shell.fixture_report_problem(&what, window, cx); }
            if let Ok(state) = std::env::var("HALTERIO_SIDEBAR_COMMIT") { shell.fixture_commit_dialog(&state, cx); }
            if std::env::var_os("HALTERIO_SIDEBAR_PULL_REQUESTS").is_some() { shell.fixture_session_pull_requests(cx); }
            if let Ok(what) = std::env::var("HALTERIO_SIDEBAR_AUTO_FIX") { shell.fixture_session_pull_requests(cx); shell.fixture_auto_fix_ci(&what, cx); }
            if std::env::var_os("HALTERIO_SIDEBAR_SERVERS").is_some() { shell.fixture_session_servers(cx); }
            if let Ok(chat_id) = std::env::var("HALTERIO_SIDEBAR_MENU") { shell.fixture_open_session_menu(chat_id, cx); }
            if let Ok(what) = std::env::var("HALTERIO_SIDEBAR_EXPORT") { shell.fixture_session_export(&what, "browser-fixture".into(), cx); }
            if let Ok(what) = std::env::var("HALTERIO_SIDEBAR_SELECT") { shell.fixture_select_sessions(vec!["chat-2".into(), "chat-3".into(), "chat-5".into()], what == "menu", cx); }
            if let Ok(what) = std::env::var("HALTERIO_OPEN_QOL") { shell.fixture_open_quality_of_life(&what, cx); }
            if std::env::var("HALTERIO_SIDEBAR_SIDE_CHATS").as_deref() == Ok("open") { shell.open_chat_for_attention("side-schema".into(), cx); }
            if let Ok(what) = std::env::var("HALTERIO_SIDEBAR_HIVE") { match what.as_str() { "dialog" => shell.fixture_open_bug_dialog(None, cx), "templates" => shell.fixture_open_bug_templates(None, cx), "template" => shell.fixture_open_bug_templates(Some("pull-request-review"), cx), "own-template" => shell.fixture_open_bug_templates(Some("my-shop"), cx), "save-template" => shell.fixture_save_template("hive-checkout".into(), "- Never push to main without asking.\n- Report what you found first, and change nothing until the person says so.\n- The staging password is in the team vault, under Checkout.\n", "- Run the checkout tests before you report.\n- One worktree each.\n", cx),"starting" => shell.fixture_pending_bug("PR Watcher".into(), false, cx), "projects" => shell.fixture_open_bug_projects(false, cx), "multiple" => shell.fixture_open_bug_projects(true, cx), "edit" | "edit-color" => shell.fixture_open_bug_dialog(Some("hive-checkout".into()), cx), "collapsed" => shell.fixture_collapse_hive(cx), "jump" => shell.fixture_hive_jump_hints(cx), "filter" => shell.fixture_hive_filter("backend".into(), cx), "connect" => shell.fixture_open_bug_projects(false, cx), "move" => shell.fixture_open_hive_move("chat-2".into(), cx), "mention" => shell.fixture_hive_mention("@ch", cx), "mention-chip" => shell.fixture_hive_mention("[@Checkout](halterio-hive:hive-checkout) the coupon test flakes on CI", cx), "handed" => shell.fixture_handed_to_bug("hive-checkout".into(), Some("browser-fixture".into()), cx), "proposal-dialog" => shell.fixture_open_proposed_bug(serde_json::from_value(fixture_proposal()).unwrap(), cx), "overview" | "file" | "playbook" | "crew-menu" | "done" | "schedule" | "schedule-empty" | "rules" | "edit-rules" | "edit-rules-conflict" | "tidied" | "tidied-diff" => { let now = chrono::Utc::now().timestamp_millis(); let file = |name: &str, text: &str, minutes: i64| halterio_proto::hive::HomeFile { name: name.into(), bytes: text.len() as u64, modified_ms: now - minutes * 60_000, preview: text.into(), tidied: None }; let notes = "# Checkout: notes\n\n## Standing context\n\nThe new checkout: cart, totals, payment and the confirmation page. One pull request per piece.\n\n## Decisions\n\n- 2026-11-18: Stripe webhooks retry three times, then page the person. From Stripe webhook retries.\n- 2026-11-17: totals are computed **on the server only** (`cart::totals`).\n\n## Crew log\n\n1. Cart totals API: running, branch `halterio/quiet-river`.\n2. Cart drawer UI: running.\n3. Coupon codes: done, [pull request #412](https://github.com/acme/fieldnotes/pull/412) open as a *draft*.\n4. Tax rounding: done.\n\n## Open question\n\n```rust\nlet total = round_half_up(line.amount * line.tax_rate);\n```\n"; let mut files = halterio_proto::hive::HomeFiles { home: "/Users/alex/Library/Application Support/Halterio/hive/hive-checkout".into(), files: vec![file("RULES.md", "# Rules for Checkout\n- Never push to main.\n- Open pull requests as drafts.\n- Ask before starting more than three sessions at once.\n", 180), file("CREW.md", "# Rules for Checkout’s crew\n- One pull request per session, as a draft.\n- Run the tests before you report.\n", 180), file("NOTES.md", notes, 4), file("playbooks/release/SKILL.md", "# Release\n- Bump the version in Cargo.toml.\n- Tag from main.\n", 120), file("reports/coupon-codes-crewcoup.md", "# Coupon codes\n\nIts result: done\nCoupon codes apply to the cart total and show in the drawer. Pull request #412 is open as a draft.\nPull request: https://github.com/acme/fieldnotes/pull/412\n\nNeeds: nothing.\n", 30), file("reports/tax-rounding-crewtax.md", "# Tax rounding\n\nIts result: done\nTotals round half up per line, as the invoices do. Nothing needed.\n", 50)] }; if what.starts_with("tidied") { files.files[2].tidied = Some(halterio_proto::hive::HomeTidy { at_ms: now - 9 * 3_600_000, before: 18 * 1024, after: 7 * 1024 }); } shell.fixture_hive_overview("hive-checkout".into(), files, match what.as_str() { "file" | "tidied-diff" => Some(("NOTES.md".to_string(), notes.to_string())), "playbook" => Some(("playbooks/release/SKILL.md".to_string(), "---\nname: release\ndescription: \"How we cut a release here\"\n---\n\n# Release\n- Bump the version in Cargo.toml.\n- Tag from main.\n".to_string())), "rules" | "edit-rules" | "edit-rules-conflict" => Some(("RULES.md".to_string(), "# Rules for Checkout\n- Never push to main.\n- Open pull requests as drafts.\n- Ask before starting more than three sessions at once.\n".to_string())), _ => None }, cx); if what.starts_with("edit-rules") { shell.fixture_edit_hive_file("hive-checkout".into(), "# Rules for Checkout\n- Never push to main.\n- Open pull requests as drafts.\n- Ask before starting more than three sessions at once.\n".into(), what == "edit-rules-conflict", cx); } if what == "tidied-diff" { shell.fixture_tidy_diff("hive-checkout".into(), tidied_notes_before(notes), cx); } if what.starts_with("schedule") { shell.fixture_hive_timers("hive-checkout".into(), hive_timers(what == "schedule"), cx); } if what == "crew-menu" { let (x, y) = std::env::var("HALTERIO_SIDEBAR_HIVE_MENU_AT").ok().and_then(|v| { let (x, y) = v.split_once(',')?; Some((x.parse().ok()?, y.parse().ok()?)) }).unwrap_or((900.0, 330.0)); shell.fixture_open_crew_menu("crew-totals".into(), gpui::point(px(x), px(y)), cx); } } _ => {} } }
            if let Some(what) = std::env::var("HALTERIO_SIDEBAR_HIVE").ok().filter(|what| hive_scenes::is(what)) { hive_scenes::open(&mut shell, &what, window, cx); }
            // H10: Checkout's first line answered "Page me" from this view (=asking: see the digest knobs).
            if std::env::var_os("HALTERIO_SIDEBAR_HIVE_ANSWERED").is_some_and(|what| what != "asking" && what != "long") { shell.fixture_answer_need("hive-checkout".into(), "Stripe webhook retries: keep retrying three times, or page you after the first failure?".into(), "Page me".into(), cx); }
            // H4: the first bug's menu (=quiet with its pull request news off).
            if std::env::var_os("HALTERIO_SIDEBAR_BUG_MENU").is_some() { shell.fixture_open_bug_menu("hive-checkout".into(), cx); }
            // H13: =empty opens Checkout's new, empty conversation.
            if std::env::var("HALTERIO_SIDEBAR_HIVE_THREADS").as_deref() == Ok("empty") { shell.fixture_open_conversation("thread-new".into(), cx); }
            // H14: Checkout's timers are known and none looks around, so its menu offers one.
            if std::env::var("HALTERIO_SIDEBAR_BUG_MENU").as_deref() == Ok("tidy") { shell.fixture_hive_timers("hive-checkout".into(), hive_timers(true), cx); }
            // H11: the Hive section's own menu ("Pause the Hive").
            if std::env::var("HALTERIO_SIDEBAR_HIVE_MENU").as_deref() == Ok("section") { shell.fixture_open_hive_section_menu(cx); }
            if let Ok(ids) = std::env::var("HALTERIO_SIDEBAR_UNSENT") { let ids = if ids.is_empty() || ids == "1" { "chat-2,chat-3,chat-7,chat-8,browser-fixture".to_string() } else { ids }; shell.fixture_unsent_drafts(ids.split(',').map(|id| (id.to_string(), "Half a thought".to_string())).collect(), cx); }
            let agents = std::env::var("HALTERIO_SIDEBAR_AGENTS").ok().and_then(|n| n.parse().ok()).unwrap_or(0);
            let draft = std::env::var("HALTERIO_SIDEBAR_DRAFT").ok();
            if agents > 0 || draft.is_some() { shell.fixture_canvas(agents, draft.as_deref(), cx); }
            if let Ok(path) = std::env::var("HALTERIO_SIDEBAR_CUSTOMIZATION") { let path = std::path::PathBuf::from(path); let source = std::fs::read_to_string(&path).expect("HALTERIO_SIDEBAR_CUSTOMIZATION names an init.luau"); customizations::fixture_load("fixture", &source, path.parent(), cx); if std::env::var_os("HALTERIO_SIDEBAR_CUSTOMIZATION_PAGE").is_some() { shell.fixture_open_customization_page("fixture", cx); } }
            if std::env::var_os("HALTERIO_SIDEBAR_CUSTOMIZATION_FIX").is_some() { let broke = customizations::checked::Broke::new("gmt-clock", "GMT clock", Some(std::path::Path::new("~/.halterio/customizations/gmt-clock")), "h1", "0.5.1", "#new-session: init:14: attempt to call a nil value"); shell.draft_new_session(&broke.prompt, cx); }
            shell
        })).unwrap();
        appearance::reapply_window_background(cx);
        state.update(cx, |_, cx| cx.notify());
        cx.activate(true);
        let transcript = running.is_some().then(|| {
            // The open session's turn: a user message, and the reply still streaming (or, =sending, not begun).
            let text = |text: &str| serde_json::json!([{"id": "t", "kind": "text", "text": text}]);
            let now = chrono::Utc::now().timestamp_millis();
            let mut entries = vec![
                serde_json::json!({"id": "u1", "role": "user", "createdAt": now - 90_000, "deviceId": "local", "parts": text("Add a status page for deployments: one row per environment, with the last deploy and who ran it.")}),
                serde_json::json!({"id": "a1", "role": "assistant", "createdAt": now - 80_000, "deviceId": "local", "status": "complete", "parts": text("Done: `/status` lists each environment with its last deploy, the commit and who ran it. It reads the deploy log, so nothing new is stored.")}),
                serde_json::json!({"id": "u2", "role": "user", "createdAt": now - 20_000, "deviceId": "local", "parts": text("Show failed deploys in red and link each commit.")}),
            ];
            if running.as_deref() != Some("sending") {
                entries.push(serde_json::json!({"id": "a2", "role": "assistant", "createdAt": now - 15_000, "deviceId": "local", "status": "streaming", "parts": text("I’ll mark failed rows with the danger colour and link each commit to its page on GitHub.")}));
            }
            serde_json::Value::Array(entries)
        });
        // Side chats on Build server: the create_chat that started one names it (Mesh M4).
        let transcript = if std::env::var("HALTERIO_SIDEBAR_SIDE_CHATS").as_deref() == Ok("remote") {
            let now = chrono::Utc::now().timestamp_millis();
            Some(serde_json::json!([
                {"id": "u1", "role": "user", "createdAt": now - 90_000, "deviceId": "local", "parts": [{"id": "t", "kind": "text", "text": "The upload test is flaky on Linux. Have it fixed on the build server."}]},
                // Still streaming, so the tool group stays open on its chip.
                {"id": "a1", "role": "assistant", "createdAt": now - 80_000, "deviceId": "local", "status": "streaming", "parts": [
                    {"id": "t", "kind": "text", "text": "I’ll have a side chat on Build server fix the upload test in its own worktree."},
                    {"id": "c1", "kind": "tool", "call": {"kind": "mcp", "server": "halterio", "tool": "create_chat", "input": {"device": "build server", "worktree": true, "prompt": "Fix the flaky upload test"}}, "isError": false, "resolved": true, "output": "Created side chat side-tests on Build server."}]}
            ]))
        } else { transcript };
        // The Hive's =setup: the only message so far is the kickoff, which the transcript hides.
        let transcript = if std::env::var("HALTERIO_SIDEBAR_HIVE").as_deref() == Ok("setup") { Some(serde_json::json!([{"id": "k1", "role": "user", "createdAt": chrono::Utc::now().timestamp_millis(), "deviceId": "local", "parts": [{"id": "t", "kind": "text", "text": halterio_proto::hive::kickoff_prompt("Mobile")}]}])) } else { transcript };
        // H18: a new bug's first words, its starters under them.
        let transcript = if std::env::var("HALTERIO_SIDEBAR_HIVE").as_deref() == Ok("starters") { let now = chrono::Utc::now().timestamp_millis(); Some(serde_json::json!([{"id": "k1", "role": "user", "createdAt": now - 90_000, "deviceId": "local", "parts": [{"id": "t", "kind": "text", "text": halterio_proto::hive::kickoff_prompt("Keep PRs green")}]}, {"id": "a1", "role": "assistant", "createdAt": now - 60_000, "deviceId": "local", "status": "complete", "parts": [{"id": "t", "kind": "text", "text": "Hi, I’m Keep PRs green. I review the pull requests waiting on you, run their tests and draft the comments. I report first and post nothing until you say so.\n\nI’ve proposed a timer for weekday mornings; it starts once you approve it."}]}])) } else { transcript };
        // A bug proposes another bug (HALTERIO_SIDEBAR_HIVE=proposal…): the person's ask, Checkout's reply, and the card.
        let transcript = if std::env::var("HALTERIO_SIDEBAR_HIVE").is_ok_and(|what| what.starts_with("proposal")) { let now = chrono::Utc::now().timestamp_millis(); let mut card = fixture_proposal(); card["id"] = "hp1".into(); card["kind"] = "hiveProposal".into(); Some(serde_json::json!([{"id": "u1", "role": "user", "createdAt": now - 120_000, "deviceId": "local", "parts": [{"id": "t", "kind": "text", "text": "The release notes keep slipping. Can someone own them?"}]}, {"id": "a1", "role": "assistant", "createdAt": now - 90_000, "deviceId": "local", "status": "complete", "parts": [{"id": "t", "kind": "text", "text": "Release notes are their own area of work, separate from the checkout, so I’d give them a bug of their own rather than a session in my crew. Here is a proposal: press the button to look it over."}]}, {"id": "hp1", "role": "system", "createdAt": now - 60_000, "deviceId": "local", "status": "complete", "parts": [card]}])) } else { transcript };
        let project_search = std::env::var("HALTERIO_SIDEBAR_SEARCH").ok();
        if transcript.is_none() && capture.is_none() && project_search.is_none() { return; }
        cx.spawn(async move |cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(800)).await;
            // Open after the composer's initial focus request, just as a click would.
            if let Some(query) = project_search {
                let _ = window.update(cx, |shell, w, cx| shell.fixture_search_projects(&query, w, cx));
            }
            if let Some(entries) = transcript {
                state.update(cx, |s, cx| { s.receive_transcript_frame(halterio_doc::TranscriptFrame::Reset { reset: serde_json::from_value(entries).unwrap() }, cx).unwrap(); cx.notify(); });
            }
            let Some(dir) = capture else { return };
            cx.background_executor().timer(std::time::Duration::from_millis(1500)).await;
            let _ = std::fs::create_dir_all(&dir);
            let file = dir.join("sidebar.png");
            if std::env::var_os("HALTERIO_SIDEBAR_SCROLL_SHELVES").is_some() {
                let _ = window.update(cx, |shell, _, cx| shell.fixture_scroll_shelves(cx));
            }
            let any: gpui::AnyWindowHandle = window.into();
            if std::env::var("HALTERIO_SIDEBAR_HIVE").as_deref() == Ok("jump") {
                // The shell reconciles hints with the active window's held modifiers.
                let _ = any.update(cx, |_, w, cx| {
                    let event = gpui::ModifiersChangedEvent {
                        modifiers: gpui::Modifiers::secondary_key(),
                        ..Default::default()
                    };
                    w.dispatch_event(gpui::PlatformInput::ModifiersChanged(event), cx);
                });
            }
            let _ = any.update(cx, |_, w, cx| { w.draw(cx).clear(); match w.render_to_image() { Ok(image) => { image.save(&file).ok(); } Err(err) => eprintln!("capture failed: {err:#}") } });
            cx.update(|cx| cx.quit());
        }).detach();
    });
    Ok(())
}

/// Two templates of the person's own (H18), for HALTERIO_SIDEBAR_HIVE=templates and =own-template.
fn own_templates() -> Vec<halterio_proto::hive::own_templates::OwnTemplate> {
    serde_json::from_value(serde_json::json!([
        {"id": "my-shop", "name": "Shop keeper", "description": "Looks after one shop end to end.", "purpose": "I look after one shop: its checkout, its stock and the mails it sends.", "rules": ["Report first; change nothing until the person says so.", "Never touch the payment settings."], "crew": ["Run the shop’s tests in your own worktree.", "Say which shop a change is for."], "createdAt": chrono::Utc::now()},
        {"id": "my-notes", "name": "Meeting notes", "description": "", "purpose": "I turn the notes of each meeting into tasks.", "rules": [], "crew": [], "createdAt": chrono::Utc::now()},
    ])).unwrap()
}

/// What Checkout proposes for HALTERIO_SIDEBAR_HIVE=proposal…: a known project, one on another computer, and a GitHub repository.
fn fixture_proposal() -> serde_json::Value {
    serde_json::json!({"name": "Release notes", "purpose": "Writes the release notes from merged pull requests every Friday", "species": "moth", "spaceIds": ["project", "a-project-elsewhere"], "githubRepos": ["acme/release-tools"]})
}

/// The Checkout bug's timers for HALTERIO_SIDEBAR_HIVE=schedule (H8): "Morning check" on weekdays,
/// next tomorrow and done last time; "Friday release notes" turned off; one paused because the
/// session it messaged went. `false`: none.
fn hive_timers(some: bool) -> halterio_proto::automations::AutomationsSnapshot {
    use halterio_proto::automations::{AutomationView, AutomationsSnapshot, ScheduleTrigger, SchedulePreset, Trigger, Weekday};
    if !some { return AutomationsSnapshot::default(); }
    let tomorrow_nine = (chrono::Local::now() + chrono::Duration::days(1)).date_naive().and_hms_opt(9, 0, 0).unwrap().and_local_timezone(chrono::Local).unwrap().with_timezone(&chrono::Utc);
    let view = |id: &str, name: &str| {
        let mut automation = halterio_proto::hive_schedule::message_chat_draft("hive-checkout", "fieldnotes", halterio_proto::HarnessId::ClaudeCode, "Europe/Zurich");
        automation.id = id.into();
        automation.name = name.into();
        AutomationView { automation, next_run_at: None, last_run: None, activity: Vec::new(), error: None, consecutive_failures: 0, running: 0, queued: 0, project_name: Some("fieldnotes".into()), stopped: None, webhook_calls: Vec::new(), unheld: None }
    };
    let mut morning = view("aut_morning", "Morning check");
    morning.next_run_at = Some(tomorrow_nine);
    morning.last_run = Some(serde_json::from_value(serde_json::json!({"id": "run_1", "automationId": "aut_morning", "trigger": {"kind": "schedule", "firedAt": chrono::Utc::now() - chrono::Duration::hours(15), "label": "Weekdays at 09:00"}, "status": "settled", "outcome": "done", "createdAt": chrono::Utc::now() - chrono::Duration::hours(15)})).unwrap());
    let mut friday = view("aut_friday", "Friday release notes");
    friday.automation.enabled = false;
    friday.automation.triggers = vec![Trigger::Schedule(ScheduleTrigger { preset: SchedulePreset::Weekly, time: Some("16:00".into()), minute: None, days: vec![Weekday::Fri], day_of_month: None, at: None, cron: None, tz: "Europe/Zurich".into() }), Trigger::Manual];
    let mut paused = view("aut_paused", "Nightly crew sweep");
    paused.automation.enabled = false;
    paused.automation.triggers = vec![Trigger::Schedule(ScheduleTrigger { preset: SchedulePreset::Daily, time: Some("22:00".into()), minute: None, days: Vec::new(), day_of_month: None, at: None, cron: None, tz: "Europe/Zurich".into() })];
    paused.error = Some("The chat this automation messages is archived or gone".into());
    AutomationsSnapshot { automations: vec![morning, friday, paused], webhooks: true, ..Default::default() }
}

/// Checkout's notes as they were before the night's tidy-up, for HALTERIO_SIDEBAR_HIVE=tidied-diff
/// (H14): the same notes with a repeated decision, chatter and finished crew lines the tidy-up dropped.
fn tidied_notes_before(notes: &str) -> String {
    notes
        .replace("## Decisions\n\n", "## Decisions\n\n- 2026-11-18: Stripe webhooks retry three times, then page the person. (Said again in the 14:10 message.)\n- 2026-11-18: talked through webhook retries with the person; they want to think about it.\n")
        .replace("4. Tax rounding: done.\n", "4. Tax rounding: done.\n5. Tax rounding, first try: failed, the rounding was per invoice. Replaced by 4.\n6. Copy review: done, nothing to change.\n")
}
