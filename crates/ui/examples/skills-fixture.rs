//! Settings → Skills (IM37), isolated. `--state` picks what shows:
//! `preview` (default: a skill fetched from Git, waiting to be installed,
//! over the list), `list` (the list alone, Remove asking for confirmation),
//! `taken` (a fetched skill whose name another skill uses), `error` (a
//! failed fetch) or `empty`. `HALTERIO_PALETTE_LIGHT` shows the light
//! appearance. No engine runs.
//!
//! `cargo run -p halterio-ui --example skills-fixture --features skills-fixture`
use chrono::Utc;
use gpui::{
    AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Render, Styled, Window,
    WindowBounds, WindowOptions, div, px, size,
};
use halterio_engine::skills_manager::{
    AGENTS, GlobalSkill, ManagedSkill, PreviewStatus, SkillPreview, SkillSource, SkillsSnapshot,
};
use halterio_proto::HarnessId;
use halterio_ui::*;

struct Fixture {
    page: Entity<settings::skills::SkillsPage>,
}

impl Render for Fixture {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx).clone();
        div()
            .size_full()
            .bg(theme.bg)
            .text_color(theme.text)
            .font_family(theme.font_sans.clone())
            .child(self.page.clone())
    }
}

fn argument(name: &str) -> Option<String> {
    let mut args = std::env::args();
    args.find(|arg| arg == name)?;
    args.next()
}

const HOME: &str = "/home/ada";

fn skill(name: &str, description: &str, dir: &str, agents: &[HarnessId]) -> GlobalSkill {
    GlobalSkill {
        name: name.into(),
        description: description.into(),
        dir: format!("{HOME}/{dir}"),
        file: format!("{HOME}/{dir}/SKILL.md"),
        agents: agents.to_vec(),
        managed: None,
    }
}

fn snapshot() -> SkillsSnapshot {
    let mut review = skill(
        "review",
        "Review a diff the way the team does: tests first, then naming, then the rest.",
        ".agents/skills/review",
        &AGENTS,
    );
    review.managed = Some(ManagedSkill {
        source: SkillSource::Git {
            url: "https://github.com/acme/agent-skills".into(),
            subfolder: Some("review".into()),
        },
        installed_at: Utc::now(),
        commit: Some("4f2c9e1a7b".into()),
    });
    let mut release = skill(
        "release-notes",
        "Write release notes from the merged pull requests since the last tag.",
        ".agents/skills/release-notes",
        &AGENTS,
    );
    release.managed = Some(ManagedSkill {
        source: SkillSource::Folder {
            path: "~/work/skills/release-notes".into(),
        },
        installed_at: Utc::now(),
        commit: None,
    });
    SkillsSnapshot {
        install_root: format!("{HOME}/.agents/skills"),
        skills: vec![
            skill(
                "frontend-design",
                "Distinctive, intentional visual design for new UI.",
                ".claude/skills/frontend-design",
                &[HarnessId::ClaudeCode, HarnessId::Cursor, HarnessId::Opencode, HarnessId::Grok],
            ),
            skill(
                "pdf",
                "Read, merge and fill PDF files.",
                ".codex/skills/pdf",
                &[HarnessId::Codex, HarnessId::Cursor],
            ),
            release,
            review,
        ],
    }
}

fn preview(status: PreviewStatus) -> (SkillSource, SkillPreview) {
    (
        SkillSource::Git {
            url: "https://github.com/acme/agent-skills".into(),
            subfolder: Some("migrations".into()),
        },
        SkillPreview {
            name: "migrations".into(),
            description: "Write and check a database migration before it ships.".into(),
            text: "---\nname: migrations\ndescription: Write and check a database migration \
                   before it ships.\n---\n\n# Migrations\n\n1. Read `db/schema.sql` and the last \
                   three migrations.\n2. Write the new migration in `db/migrations/`, one change \
                   per file.\n3. Run `scripts/check-migration.sh <file>` and fix what it \
                   reports.\n4. Never edit a migration that has shipped.\n"
                .into(),
            truncated: false,
            files: 4,
            bytes: 6 * 1024 + 300,
            scripts: vec!["scripts/check-migration.sh".into()],
            skipped: 1,
            commit: Some("9d81be04c3a1".into()),
            status,
        },
    )
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    let scene = argument("--state").unwrap_or_else(|| "preview".into());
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
            let state = cx.new(|_| state::AppState::new());
            cx.open_window(
                WindowOptions {
                    window_background: theme::Theme::of(cx).window_background_appearance(),
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        gpui::point(px(40.), px(40.)),
                        size(px(900.), px(1000.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| {
                    let page = cx.new(|cx| {
                        let mut page = settings::skills::SkillsPage::new(state, cx);
                        let typed = "https://github.com/acme/agent-skills";
                        match scene.as_str() {
                            "empty" => page.fixture_show(
                                SkillsSnapshot {
                                    install_root: format!("{HOME}/.agents/skills"),
                                    skills: vec![],
                                },
                                None,
                                "",
                                cx,
                            ),
                            "list" => {
                                page.fixture_show(snapshot(), None, "", cx);
                                page.fixture_state(Some("review"), None, cx);
                            }
                            "taken" => page.fixture_show(
                                snapshot(),
                                Some(preview(PreviewStatus::Taken)),
                                typed,
                                cx,
                            ),
                            "other" => page.fixture_show(
                                snapshot(),
                                Some(preview(PreviewStatus::OtherSource)),
                                typed,
                                cx,
                            ),
                            "error" => {
                                page.fixture_show(snapshot(), None, "ext::sh -c id", cx);
                                page.fixture_state(
                                    None,
                                    Some("That isn’t a Git address Halterio can fetch from."),
                                    cx,
                                );
                            }
                            _ => page.fixture_show(
                                snapshot(),
                                Some(preview(PreviewStatus::New)),
                                typed,
                                cx,
                            ),
                        }
                        page
                    });
                    cx.new(|_| Fixture { page })
                },
            )
            .expect("open the skills fixture");
            cx.activate(true);
            cx.on_window_closed(|cx, _| cx.quit()).detach();
        });
    Ok(())
}
