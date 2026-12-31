//! Titlebar activity hairline (sidebar-redesign §3.8): a 1px sweep under the
//! titlebar while any agent runs; reduced motion holds it still. It says
//! "running", so it takes the busy role (Periwinkle on Halterio), not the
//! accent (identity §2, accent discipline).

use super::*;
use gpui::{Animation, AnimationExt as _};

/// One pass of the sweep.
const HAIRLINE_PERIOD_MS: u64 = 1800;
/// The sweep's lit segment, as a share of the line.
const HAIRLINE_SEGMENT: f32 = 0.28;

impl Shell {
    /// Whether any visible session's agent is working right now.
    pub(super) fn any_agent_running(&self, cx: &App) -> bool {
        let state = self.state.read(cx);
        let now = Utc::now();
        state.visible_chats().any(|chat| {
            state.display_status_for(chat, now) == halterio_proto::ChatIndicator::Working
        })
    }

    /// The 1px busy line under the titlebar while an agent runs.
    pub(super) fn render_activity_hairline(&self, cx: &App) -> Option<AnyElement> {
        if !self.any_agent_running(cx) {
            return None;
        }
        let line = div()
            .absolute()
            .left_0()
            .right_0()
            .top(px(Theme::TITLEBAR_HEIGHT - 1.0))
            .h(px(1.0))
            .overflow_hidden()
            .debug_selector(|| "activity-hairline".into());
        if self.reduced_motion {
            let busy = Theme::of(cx).busy;
            return Some(line.bg(busy.opacity(0.45)).into_any_element());
        }
        Some(
            line.child(self.activity_hairline.clone())
                .into_any_element(),
        )
    }
}

/// The sweep, in a view of its own. An animation asks for its next frame by
/// notifying the view it renders in; drawn by the shell itself, the sweep
/// notified the shell every frame an agent ran, and the shell's observers
/// (sidebar, transcript) rebuilt at display rate. Here a frame notifies this
/// view alone and the cached panes stay as they are.
pub(super) struct ActivityHairline;

impl Render for ActivityHairline {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = Theme::of(cx).busy;
        div().size_full().relative().child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .w(gpui::relative(HAIRLINE_SEGMENT))
                .bg(gpui::linear_gradient(
                    90.0,
                    gpui::linear_color_stop(busy.opacity(0.0), 0.0),
                    gpui::linear_color_stop(busy, 1.0),
                ))
                .with_animation(
                    "activity-hairline-sweep",
                    Animation::new(std::time::Duration::from_millis(HAIRLINE_PERIOD_MS)).repeat(),
                    |el, t| el.left(gpui::relative(sweep_left(t))),
                ),
        )
    }
}

/// The lit segment's left edge for sweep progress `t`: it enters from the
/// left edge and leaves past the right.
fn sweep_left(t: f32) -> f32 {
    -HAIRLINE_SEGMENT + t.clamp(0.0, 1.0) * (1.0 + HAIRLINE_SEGMENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    /// What moves while a session works: the hairline, the working wings of
    /// the transcript's line and the sidebar's row, and nothing else.
    struct Working {
        hairline: Entity<ActivityHairline>,
        draws: std::rc::Rc<std::cell::Cell<usize>>,
    }

    impl Render for Working {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.draws.set(self.draws.get() + 1);
            let glyph = Theme::of(cx).glyph;
            div()
                .size_full()
                .child(crate::loaders::wing_spinner_square("line", 2.5, glyph))
                .child(crate::loaders::wing_spinner(
                    "row",
                    2.0,
                    glyph,
                    cx.entity_id(),
                    cx,
                ))
                .child(self.hairline.clone())
        }
    }

    /// DAN-151: a covered window redrew at the display's rate for as long as
    /// a session worked.
    #[gpui::test]
    fn a_working_session_barely_draws_a_window_nobody_works_in(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(Theme::default()));
        let draws = std::rc::Rc::new(std::cell::Cell::new(0));
        let (_, cx) = cx.add_window_view(|_, cx| Working {
            hairline: cx.new(|_| ActivityHairline),
            draws: draws.clone(),
        });
        let mut two_seconds = |active: bool| {
            if active {
                cx.update(|window, _| window.activate_window());
            } else {
                cx.deactivate_window();
            }
            cx.run_until_parked();
            draws.set(0);
            // A 120 Hz display.
            for _ in 0..240 {
                cx.update(|window, cx| window.simulate_next_frame(cx));
                cx.background_executor
                    .advance_clock(std::time::Duration::from_micros(8_333));
                cx.run_until_parked();
            }
            draws.get()
        };
        let active = two_seconds(true);
        assert!(active >= 230, "{active} draws in the active window");
        let inactive = two_seconds(false);
        assert!(
            (4..=8).contains(&inactive),
            "{inactive} draws behind others"
        );
        let back = two_seconds(true);
        assert!(back >= 230, "{back} draws after coming back");
    }

    /// The session titlebar over a wide window, with the palette overlay.
    struct TitlebarHost(Entity<Shell>);

    impl Render for TitlebarHost {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let viewport = window.viewport_size();
            self.0.update(cx, |shell, cx| {
                let bar = shell.render_session_title_bar(cx);
                let palette = shell.render_command_palette(viewport, window, cx);
                div().size_full().relative().child(bar).children(palette)
            })
        }
    }

    fn setup(cx: &mut TestAppContext) -> (Entity<Shell>, &mut VisualTestContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            halterio_editor::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
            settings::init(UiSettings::default(), dir.path(), cx);
            crate::composer::init(cx, ComposerSendBehavior::default());
        });
        let (host, cx) = cx.add_window_view(|_, cx| {
            TitlebarHost(cx.new(|cx| {
                let state = cx.new(|_| AppState::new());
                let mut shell = Shell::new(
                    state,
                    EngineBootConfig {
                        data_dir: dir.path().into(),
                        ipc_port: 0,
                        edge_url: "http://127.0.0.1:1".into(),
                        edge_token: None,
                        org_id: None,
                        workos_client_id: None,
                        default_harness: halterio_proto::HarnessId::Mock,
                    },
                    cx,
                );
                shell.reduced_motion = true;
                shell
            }))
        });
        let shell = host.read_with(cx, |host, _| host.0.clone());
        cx.simulate_resize(gpui::size(px(1400.0), px(900.0)));
        // Twice: the band measures itself on the first frame.
        for _ in 0..2 {
            cx.update(|window, cx| window.draw(cx).clear());
        }
        (shell, cx)
    }

    #[gpui::test]
    fn the_titlebar_has_no_search_field_and_cmd_k_centers(cx: &mut TestAppContext) {
        let (shell, cx) = setup(cx);
        assert!(cx.debug_bounds("titlebar-search").is_none());

        shell.update_in(cx, |shell, window, cx| {
            shell.toggle_command_palette(window, cx)
        });
        for _ in 0..2 {
            cx.update(|window, cx| window.draw(cx).clear());
        }
        let card = cx.debug_bounds("command-palette").unwrap();
        assert!(
            (f32::from(card.center().x) - 700.0).abs() < 1.0,
            "card {card:?}"
        );
    }

    #[test]
    fn the_sweep_crosses_the_whole_line() {
        assert_eq!(sweep_left(0.0), -HAIRLINE_SEGMENT);
        assert!((sweep_left(1.0) - 1.0).abs() < 1e-6);
    }
}
