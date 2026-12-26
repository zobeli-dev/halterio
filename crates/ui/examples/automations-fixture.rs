//! The Automations page, isolated (docs/design/automations.md §4.12): three
//! automations (one paused in its Error state), an inbox, a pending change an
//! agent proposed, and a history with skip reasons. No engine runs.
//!
//! `HALTERIO_AUTOMATIONS=<list|inbox|empty|detail|history|new|folder|chain|template|linear|linear-waiting|linear-key|linear-connected|cloud|cloud-waking|cloud-new|stopped|stopped-detail|stopped-history|message>` picks the view
//! (default `list`); `HALTERIO_PALETTE_LIGHT` the light appearance;
//! `--capture <dir>` saves `<view>.png` there and quits.
//!
//! `cargo run -p halterio-ui --example automations-fixture --features automations-fixture`
//!
//! Saved launches (IM49): `launch` (an automation on Launch 1), `launch-menu`
//! (its shortcut menu open), `launch-shortcuts` (Settings → Shortcuts with two
//! saved launches; `HALTERIO_FIXTURE_SHORTCUTS_END` scrolls to them).
//!
//! A bug's timer (H8): `message` opens a new timer that messages the bug
//! Checkout, the editor's `message_chat` form.
//!
//! A level the agent can't hold here (DAN-120): `unheld` (the list on a
//! Windows computer), `unheld-detail` (one waiting for the choice),
//! `unheld-outside` (the same with outside text), `unheld-allowed` (chosen),
//! `unheld-settings` (the general setting covers it), `unheld-new` (a new
//! one), `unheld-message` (one that messages a session).
//!
//! A webhook (H15): `webhook` (a signed webhook automation that messages
//! Checkout), `webhook-key` (the one-time key box after Rotate),
//! `webhook-rotate` (Rotate's confirmation),
//! `webhook-calls` (its Run history with Calls received), `webhook-new`
//! (a new automation's webhook row before it is saved).

use chrono::{DateTime, TimeDelta, Utc};
use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
use halterio_proto::HarnessId;
use halterio_proto::automations::{
    AutomationRun, AutomationView, AutomationsSnapshot, DayActivity, DiffStat, Outcome,
    PendingChange, RunStatus, RunTrigger, SkipReason, TriggerKind, template,
};
use halterio_ui::*;

fn run(
    id: &str,
    automation: &str,
    hours_ago: i64,
    status: RunStatus,
    outcome: Option<Outcome>,
    label: &str,
    summary: Option<&str>,
) -> AutomationRun {
    let at = Utc::now() - TimeDelta::hours(hours_ago);
    AutomationRun {
        id: id.into(),
        automation_id: automation.into(),
        trigger: RunTrigger {
            kind: TriggerKind::Schedule,
            event_id: None,
            scheduled_for: Some(at),
            fired_at: at,
            catch_up: false,
            label: label.into(),
        },
        status,
        skip_reason: None,
        outcome,
        summary: summary.map(str::to_string),
        error: None,
        chat_id: Some(format!("chat-{id}")),
        branch: None,
        diff_stat: None,
        notes: Vec::new(),
        read: false,
        archived: false,
        created_at: at,
        started_at: Some(at),
        finished_at: Some(at + TimeDelta::minutes(4)),
    }
}

fn activity(seed: u32) -> Vec<DayActivity> {
    (0..30)
        .map(|day: u32| {
            let n = (day * 7 + seed * 3) % 5;
            DayActivity {
                runs: if n == 0 { 0 } else { 1 + n / 3 },
                findings: u32::from(n == 4),
                failures: u32::from(seed == 2 && day > 25),
                skipped: u32::from(n == 1),
            }
        })
        .collect()
}

fn snapshot() -> (AutomationsSnapshot, Vec<AutomationRun>) {
    let now = Utc::now();
    let mut audit = template(
        "nightly-audit",
        "fieldnotes",
        HarnessId::Codex,
        "Europe/Zurich",
    )
    .unwrap();
    audit.id = "aut_audit".into();
    audit.name = "Find critical bugs".into();
    audit.memory = true;
    let mut slack = halterio_proto::automations::tool_from_preset("slack").unwrap();
    slack.ready = true;
    let mut sentry = halterio_proto::automations::tool_from_preset("sentry").unwrap();
    sentry.ready = false;
    audit.tools = vec![slack, sentry];
    let mut ci = template("fix-ci", "backend", HarnessId::ClaudeCode, "UTC").unwrap();
    ci.id = "aut_ci".into();
    let mut digest =
        template("daily-digest", "website", HarnessId::Codex, "Europe/Zurich").unwrap();
    digest.id = "aut_digest".into();

    let mut fixed = run(
        "r1",
        "aut_ci",
        1,
        RunStatus::Settled,
        Some(Outcome::Done),
        "PR #142: CI failed (github-actions)",
        Some(
            "The integration test raced the migration. Added an explicit wait and committed it on halterio/fix-ci-142 for review.",
        ),
    );
    fixed.trigger.kind = TriggerKind::Pr;
    fixed.diff_stat = Some(DiffStat {
        files: 2,
        insertions: 14,
        deletions: 3,
    });
    fixed.branch = Some("halterio/fix-ci-142".into());
    let mut blocked = run(
        "r2",
        "aut_audit",
        9,
        RunStatus::Settled,
        Some(Outcome::Blocked),
        "Daily at 02:30 (Europe/Zurich)",
        Some(
            "rusqlite 0.33 changes the bundled SQLite build. Upgrade now or pin? Needs your call.",
        ),
    );
    blocked.trigger.catch_up = true;
    let mut failed = run(
        "r3",
        "aut_digest",
        27,
        RunStatus::Failed,
        None,
        "Weekdays at 09:00 (Europe/Zurich)",
        None,
    );
    failed.error = Some("gh: authentication required".into());

    let history = vec![
        blocked.clone(),
        {
            let mut r = run(
                "h1",
                "aut_audit",
                33,
                RunStatus::Settled,
                Some(Outcome::NoAction),
                "Daily at 02:30 (Europe/Zurich)",
                Some("Everything current."),
            );
            r.archived = true;
            r.read = true;
            r
        },
        {
            let mut r = run(
                "h2",
                "aut_audit",
                57,
                RunStatus::Skipped,
                None,
                "Daily at 02:30 (Europe/Zurich)",
                None,
            );
            r.skip_reason = Some(SkipReason::Missed);
            r.chat_id = None;
            r
        },
        {
            let mut r = run(
                "h3",
                "aut_audit",
                81,
                RunStatus::Settled,
                Some(Outcome::Done),
                "Run now",
                Some("3 crates behind: tokio, serde, rusqlite. No advisories."),
            );
            r.trigger.kind = TriggerKind::Manual;
            r
        },
    ];

    let mut proposed = ci.clone();
    proposed.action.sandbox = Some(halterio_proto::SandboxLevel::DangerFullAccess);
    proposed.policy.timeout_minutes = 120;
    let pending = PendingChange {
        id: "chg_1".into(),
        automation_id: Some("aut_ci".into()),
        proposed,
        requested_by_chat: Some("chat-x".into()),
        note: Some("The e2e suite needs network access to the staging database.".into()),
        created_at: now - TimeDelta::minutes(20),
        unheld: None,
    };

    let view = |automation,
                next: Option<DateTime<Utc>>,
                last: Option<AutomationRun>,
                seed,
                project: &str| AutomationView {
        automation,
        next_run_at: next,
        last_run: last,
        activity: activity(seed),
        error: None,
        consecutive_failures: 0,
        running: 0,
        queued: 0,
        project_name: Some(project.into()),
        stopped: None,
        webhook_calls: Vec::new(),
        unheld: None,
    };
    let mut digest_view = view(digest, None, Some(failed.clone()), 2, "website");
    digest_view.error =
        Some("Paused after 5 failures in a row. Last error: gh: authentication required".into());
    digest_view.consecutive_failures = 5;
    let mut ci_view = view(ci, None, Some(fixed.clone()), 1, "backend");
    ci_view.running = 1;
    let snapshot = AutomationsSnapshot {
        automations: vec![
            view(
                audit,
                Some(now + TimeDelta::hours(14)),
                Some(blocked.clone()),
                0,
                "fieldnotes",
            ),
            ci_view,
            digest_view,
        ],
        pending: vec![pending],
        inbox: vec![fixed, blocked, failed],
        chats: Default::default(),
        max_concurrent_runs: 2,
        integrations: Default::default(),
        sign_in: Vec::new(),
        webhooks: true,
        levels: None,
    };
    (snapshot, history)
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    let what = std::env::var("HALTERIO_AUTOMATIONS").unwrap_or_else(|_| "list".into());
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
                s.local_device_id = Some("local".into());
                s.spaces_synced = true;
                s.spaces = ["fieldnotes", "backend", "website"]
                    .iter()
                    .map(|id| {
                        serde_json::from_value(serde_json::json!({
                            "id": id,
                            "deviceId": "local",
                            "path": format!("/projects/{id}"),
                            "createdAt": "2026-09-08T00:00:00Z",
                        }))
                        .unwrap()
                    })
                    .collect();
                // With a Cloud computer: the page's device select, and the
                // computer's clone in its project picker.
                if what.starts_with("cloud") {
                    s.cloud_computer_devices
                        .insert("cc-dev".into(), "Cloud computer".into());
                    s.spaces.push(
                        serde_json::from_value(serde_json::json!({
                            "id": "halterio-clone",
                            "deviceId": "cc-dev",
                            "path": "/home/user/.halterio/repos/halterio",
                            "createdAt": "2026-11-09T00:00:00Z",
                        }))
                        .unwrap(),
                    );
                }
                // H8: the bug Checkout, in fieldnotes, for `message`.
                if what.ends_with("message") || what.starts_with("webhook") {
                    s.chats.push(
                        serde_json::from_value(serde_json::json!({
                            "id": "hive-checkout", "title": "Checkout", "deviceId": "local",
                            "spaceId": "fieldnotes", "archived": false,
                            "createdAt": "2026-11-20T00:00:00Z",
                            "config": { "harness": "claude-code", "sandbox": "workspace-write" },
                        }))
                        .unwrap(),
                    );
                    s.sidebar_preferences.hive = vec![
                        serde_json::from_value(serde_json::json!({
                            "sessionId": "hive-checkout", "species": "bee",
                            "createdAt": "2026-11-20T00:00:00Z",
                        }))
                        .unwrap(),
                    ];
                }
                s
            });
            let (snapshot, history) = snapshot();
            let shown = what.clone();
            // IM49: the Shortcuts page's Saved launches rows.
            if what == "launch-shortcuts" {
                settings::update(settings::SavePolicy::Immediate, cx, |s| {
                    s.launches.assign("aut_audit", "Find critical bugs", Some(0));
                    s.launches.assign("aut_ci", "Fix CI failures", Some(1));
                    s.keymap.set(settings::ShortcutId::Launch(0), "mod-alt-1".into());
                });
                let keymap = settings::current(cx).keymap;
                cx.open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(900.), px(860.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        cx.new(|cx| {
                            settings::shortcuts::ShortcutsPage::new(
                                state,
                                keymap,
                                false,
                                settings::ComposerSendBehavior::default(),
                                cx,
                            )
                        })
                    },
                )
                .expect("open the Shortcuts page");
                cx.activate(true);
                return;
            }
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(1000.), px(1400.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        cx.new(|cx| {
                            let mut page =
                                automations::AutomationsPage::fixture(state, snapshot, history, cx);
                            page.fixture_show(&shown, cx);
                            page
                        })
                    },
                )
                .expect("open the Automations fixture");
            cx.activate(true);
            if let Some(dir) = capture.clone() {
                let name = what.clone();
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(1500))
                        .await;
                    let _ = std::fs::create_dir_all(&dir);
                    let window: gpui::AnyWindowHandle = window.into();
                    let _ = window.update(cx, |_, w, cx| {
                        w.draw(cx).clear();
                        if let Ok(image) = w.render_to_image() {
                            image.save(dir.join(format!("{name}.png"))).ok();
                        }
                    });
                    let _ = cx.update(|cx| cx.quit());
                })
                .detach();
            }
        });
    Ok(())
}
