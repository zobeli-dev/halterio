//! The secret request card above the composer: an agent asked for a token it
//! can't get any other way. HALTERIO_SECRET_FILE shows the file delivery's
//! note, HALTERIO_SECRET_ERROR an error under the field, HALTERIO_SECRET_MORE
//! a second card waiting, HALTERIO_PALETTE_LIGHT the light appearance.
//! Nothing is sent.
use chrono::Utc;
use gpui::{
    AppContext, Bounds, Context, Entity, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use halterio_proto::secret_requests::{SecretDelivery, SecretRequest};
use halterio_ui::*;

struct Fixture {
    card: Entity<secret_request::SecretRequestCard>,
    composer: Entity<composer::Composer>,
}

impl Render for Fixture {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx).clone();
        div()
            .size_full()
            .bg(theme.surface)
            .text_color(theme.text)
            .font_family(theme.font_sans.clone())
            .flex()
            .flex_col()
            .justify_end()
            .child(
                div()
                    .w(px(720.0))
                    .mx_auto()
                    .child(div().mb(px(8.0)).child(self.card.clone()))
                    .child(self.composer.clone()),
            )
    }
}

fn requests() -> Vec<SecretRequest> {
    let file = std::env::var_os("HALTERIO_SECRET_FILE").is_some();
    let now = Utc::now();
    let mut requests = vec![SecretRequest {
        id: "sr_fixture".into(),
        chat_id: "chat-fixture".into(),
        label: "GitHub token".into(),
        reason: "To open the pull request for this branch. Create a fine-grained token with \
                 Contents and Pull requests write access at github.com/settings/tokens."
            .into(),
        placeholder: Some("github_pat_…".into()),
        delivery: if file {
            SecretDelivery::File
        } else {
            SecretDelivery::SecretRef
        },
        created_at: now,
        expires_at: now + chrono::Duration::minutes(10),
    }];
    if std::env::var_os("HALTERIO_SECRET_MORE").is_some() {
        requests.push(SecretRequest {
            id: "sr_fixture_2".into(),
            label: "Sentry auth token".into(),
            reason: "For the triage automation's Sentry tool.".into(),
            placeholder: None,
            ..requests[0].clone()
        });
    }
    requests
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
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
            history::init(
                settings.git_history_columns,
                settings.git_history_column_widths,
                settings.git_history_column_order,
                settings.git_history_author_display,
                cx,
            );
            composer::init(cx, settings.composer_send_behavior);
            app_menus::init(cx);
            let state = cx.new(|_| state::AppState::new());
            cx.open_window(
                WindowOptions {
                    window_background: theme::Theme::of(cx).window_background_appearance(),
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        gpui::point(px(40.), px(40.)),
                        size(px(820.), px(640.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| {
                    let card = cx.new(|cx| {
                        let mut card =
                            secret_request::SecretRequestCard::fixture(state.clone(), requests(), cx);
                        if std::env::var_os("HALTERIO_SECRET_ERROR").is_some() {
                            card.fixture_error(
                                "Secrets travel only over an end-to-end encrypted connection. \
                                 Answer this on the device the agent runs on, or pair with it \
                                 (Settings → Remote access).",
                                cx,
                            );
                        }
                        card
                    });
                    let composer = cx.new(|cx| composer::Composer::new(state, cx));
                    cx.new(|_| Fixture { card, composer })
                },
            )
            .expect("open the secret request fixture");
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            cx.activate(true);
        });
    Ok(())
}
