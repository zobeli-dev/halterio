//! The new-session canvas around the composer (docs/design/halterio-identity.md
//! §8): the colour mark and headline above it, and below it a live line such
//! as "3 running · 2 need you".
//!
//! The counts are the sidebar's own groups (`AttentionGroup`: Needs you is
//! asking for input, failed, or finished and not seen; Running is working),
//! over the rows the sidebar lists for its project filter, side-chat
//! escalation included. "N need you" opens the session that has waited
//! longest; "N running" is plain text. With neither, there is no line.
//!
//! The group is centred as a whole: the composer moves down by half the
//! difference between what sits above and below it
//! (`composer_dock::DockState::hero_shift`). A short window drops the mark,
//! then the headline (`canvas_hero::Heading::fitting`).

use super::*;
use crate::canvas_hero::{self, Heading};
use halterio_proto::view::AttentionGroup;

/// The composer's slot below its pill: the gap, the footer row (the Git
/// chips on a Git project) and the slot's bottom padding.
const CANVAS_COMPOSER_CHROME: f32 =
    Theme::SPACE_SM + crate::composer::SESSION_FOOTER_HEIGHT - Theme::SPACE_SM + Theme::SPACE_LG;
/// The least room the canvas group keeps from the titlebar and the window's
/// bottom edge before it drops the mark, then the headline.
const CANVAS_AIR: f32 = 24.0;

/// What the summary line counts.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct CanvasCounts {
    pub running: usize,
    pub needs_you: usize,
    /// The Needs you session that has waited longest.
    pub oldest_needs_you: Option<String>,
}

/// The sidebar's Running and Needs you groups, over the rows it lists for
/// `filter`.
pub(super) fn canvas_counts(
    state: &AppState,
    filter: Option<&str>,
    now: chrono::DateTime<Utc>,
) -> CanvasCounts {
    let mut counts = CanvasCounts::default();
    // Newest activity first, so the last Needs you row has waited longest.
    for (status, chat) in state.sidebar_chats(now, filter) {
        match AttentionGroup::of(side_chat_attention::escalate(status, state, chat, now)) {
            AttentionGroup::NeedsYou => {
                counts.needs_you += 1;
                counts.oldest_needs_you = Some(chat.id.clone());
            }
            AttentionGroup::Running => counts.running += 1,
            AttentionGroup::Recent => {}
        }
    }
    counts
}

/// "3 running", "1 needs you", "2 need you".
pub(super) fn summary_parts(counts: &CanvasCounts) -> (Option<String>, Option<String>) {
    let running = (counts.running > 0).then(|| format!("{} running", counts.running));
    let needs_you = match counts.needs_you {
        0 => None,
        1 => Some("1 needs you".to_string()),
        n => Some(format!("{n} need you")),
    };
    (running, needs_you)
}

/// The canvas group's pieces for one frame.
pub(super) struct CanvasGroup {
    pub above: Option<AnyElement>,
    pub below: Option<AnyElement>,
    /// See `DockState::hero_shift`.
    pub shift: f32,
}

impl Shell {
    /// The heading above the new-session composer and the summary line under
    /// it, as children of the composer's slot, at `opacity` (the canvas
    /// chrome's reveal).
    pub(super) fn render_canvas_group(
        &mut self,
        opacity: f32,
        cx: &mut Context<Self>,
    ) -> CanvasGroup {
        if opacity <= 0.0 {
            // In a session: nothing to count or paint; keep the last shift
            // for the route back to the canvas.
            return CanvasGroup {
                above: None,
                below: None,
                shift: self.composer_dock.borrow().hero_shift,
            };
        }
        let theme = Theme::of(cx).clone();
        let counts = canvas_counts(
            self.state.read(cx),
            self.settings.space_filter.as_deref(),
            Utc::now(),
        );
        let (running, needs_you) = summary_parts(&counts);
        // Halterio: the parts of the canvas a customization hides
        // (`halterio.hide`, docs/customizations.md).
        let hides = |element| crate::customizations::hidden(element, cx);
        let (hide_mark, hide_headline, hide_summary) = (
            hides(halterio_customize::Element::NewSessionMark),
            hides(halterio_customize::Element::NewSessionHeadline),
            hides(halterio_customize::Element::NewSessionSummary),
        );
        let has_line = (running.is_some() || needs_you.is_some()) && !hide_summary;
        // Halterio: `#new-session` customizations (docs/customizations.md),
        // a box of fixed height under the summary line.
        let customized = crate::customizations::canvas_views(&self.state, cx);
        let below_height = if has_line {
            canvas_hero::SUMMARY_GAP + canvas_hero::SUMMARY_LINE
        } else {
            0.0
        } + if customized.is_some() {
            canvas_hero::SUMMARY_GAP + crate::customizations::CANVAS_HEIGHT
        } else {
            0.0
        };
        let composer = self.composer.read(cx);
        // The composer's slot: the pill plus the footer row under it.
        let composer_height = composer
            .surface_bounds()
            .get()
            .map_or(crate::composer::COMPOSER_MIN_HEIGHT, |bounds| {
                f32::from(bounds.size.height)
            })
            + CANVAS_COMPOSER_CHROME;
        let drafts_open = composer.drafts_open;
        // The titlebar band at both ends, and some air beyond it: a mark
        // pressed against the titlebar reads as crowded, not centred.
        let available = self.viewport_height - 2.0 * (Theme::TITLEBAR_HEIGHT + CANVAS_AIR);
        let nothing = Heading {
            mark: false,
            headline: false,
        };
        let mut heading = if drafts_open || hide_headline {
            nothing
        } else {
            Heading::fitting(available, composer_height, below_height)
        };
        heading.mark &= !hide_mark;
        // Halterio: `#new-session`, replaced (docs/customizations.md): a
        // customization draws in place of the mark and the headline, in a
        // box of fixed height. A window too short for the box shows neither;
        // `None` (nothing replaces it, or it returned nil or failed) keeps
        // Halterio's own heading.
        let hero_height = canvas_hero::SELECTOR_CLEARANCE
            + canvas_hero::HEADLINE_GAP
            + crate::customizations::CANVAS_HERO_HEIGHT;
        let hero = (!drafts_open)
            .then(|| crate::customizations::canvas_replacement(&self.state, cx))
            .flatten();
        if hero.is_some() {
            heading = nothing;
        }
        let hero = hero.filter(|_| composer_height + hero_height + below_height <= available);
        let above_height = if hero.is_some() {
            hero_height
        } else {
            heading.height()
        };
        let shift = (above_height - below_height) / 2.0;
        let above = hero.or_else(|| canvas_hero::heading(&theme, heading)).map(|heading| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(gpui::relative(1.0))
                .pb(px(
                    canvas_hero::SELECTOR_CLEARANCE + canvas_hero::HEADLINE_GAP
                ))
                .flex()
                .justify_center()
                .opacity(opacity)
                .child(heading)
                .into_any_element()
        });
        let below = has_line.then(|| {
            let dot = |color: gpui::Hsla| div().size(px(6.0)).rounded_full().bg(color);
            let running = running.map(|label| {
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .text_color(theme.text_muted)
                    .child(dot(theme.busy))
                    .child(SharedString::from(label))
            });
            let needs_you =
                needs_you
                    .zip(counts.oldest_needs_you.clone())
                    .map(|(label, chat_id)| {
                        let hover: SharedString = "canvas-needs-you".into();
                        let open = chat_id.clone();
                        let keyboard_open = chat_id;
                        div()
                            .id("canvas-needs-you")
                            .debug_selector(|| "canvas-needs-you".into())
                            .h(px(canvas_hero::SUMMARY_LINE))
                            .px(px(6.0))
                            .mx(px(-6.0))
                            .rounded(px(Theme::CONTROL_RADIUS))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .cursor_pointer()
                            .text_color(motion::hover_blend(&hover, theme.text_muted, theme.text))
                            .bg(motion::hover_blend(
                                &hover,
                                gpui::transparent_black(),
                                theme.element_hover,
                            ))
                            .on_hover(motion::hover_listener(hover.clone()))
                            .role(gpui::Role::Button)
                            .aria_label("Open the session that has waited longest for you")
                            .tab_index(0)
                            .focus_visible(|style| style.border_1().border_color(theme.accent))
                            .tooltip(crate::settings::widgets::text_tooltip(
                                "Open the session that has waited longest",
                            ))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_chat_for_attention(open.clone(), cx)
                            }))
                            .on_key_down(cx.listener(
                                move |this, event: &gpui::KeyDownEvent, _, cx| {
                                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                        cx.stop_propagation();
                                        this.open_chat_for_attention(keyboard_open.clone(), cx);
                                    }
                                },
                            ))
                            .child(dot(theme.shell.status_attention))
                            .child(SharedString::from(label))
                    });
            let both = running.is_some() && needs_you.is_some();
            div()
                .h(px(canvas_hero::SUMMARY_LINE))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .text_size(crate::typography::ui_rems(12.0))
                .debug_selector(|| "canvas-summary".into())
                .children(running)
                .when(both, |el| {
                    el.child(
                        div()
                            .text_color(theme.text_faint)
                            .child(SharedString::from("·")),
                    )
                })
                .children(needs_you)
        });
        let below = (has_line || customized.is_some()).then(|| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(gpui::relative(1.0))
                .pt(px(canvas_hero::SUMMARY_GAP))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(canvas_hero::SUMMARY_GAP))
                .opacity(opacity)
                .children(below)
                .children(customized)
                .into_any_element()
        });
        CanvasGroup {
            above,
            below,
            shift,
        }
    }
}

/// The agents the fixtures can make ready: (agent, name, model).
pub const FIXTURE_AGENTS: [(halterio_proto::HarnessId, &str, &str); 7] = [
    (
        halterio_proto::HarnessId::ClaudeCode,
        "Claude Code",
        "Sonnet 4.6",
    ),
    (halterio_proto::HarnessId::Codex, "Codex", "GPT-5.4"),
    (halterio_proto::HarnessId::Cursor, "Cursor", "Composer 2"),
    (halterio_proto::HarnessId::Opencode, "OpenCode", "Kimi K2"),
    (halterio_proto::HarnessId::Grok, "Grok", "Grok 4"),
    (halterio_proto::HarnessId::Devin, "Devin", "Devin 2"),
    (halterio_proto::HarnessId::Pi, "Pi", "Pi 1"),
];

impl Shell {
    /// Fixtures: make the first `agents` of [`FIXTURE_AGENTS`] ready on the
    /// target computer, and type `draft` into the composer.
    #[doc(hidden)]
    pub fn fixture_canvas(&mut self, agents: usize, draft: Option<&str>, cx: &mut Context<Self>) {
        let pickers = self.composer.read(cx).pickers().clone();
        if agents > 0 {
            pickers.update(cx, |pickers, cx| {
                pickers
                    .fixture_agent_catalog(&FIXTURE_AGENTS[..agents.min(FIXTURE_AGENTS.len())], cx)
            });
        }
        if let Some(draft) = draft {
            self.composer.update(cx, |composer, cx| {
                composer
                    .input
                    .update(cx, |input, cx| input.set_text(draft, cx));
                cx.notify();
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(id: &str, minutes_ago: i64, space: Option<&str>) -> halterio_proto::Chat {
        let at = Utc::now() - chrono::Duration::minutes(minutes_ago);
        serde_json::from_value(serde_json::json!({
            "id": id, "title": id, "deviceId": "local", "archived": false,
            "spaceId": space, "createdAt": at, "lastMessageAt": at, "lastSeenAt": at,
        }))
        .unwrap()
    }

    fn session(id: &str, status: &str) -> halterio_proto::Session {
        serde_json::from_value(serde_json::json!({
            "chatId": id, "deviceId": "local", "status": status,
            "startedAt": Utc::now(), "updatedAt": Utc::now(),
        }))
        .unwrap()
    }

    fn space(id: &str, path: &str) -> halterio_proto::Space {
        serde_json::from_value(serde_json::json!({
            "id": id, "deviceId": "local", "path": path, "createdAt": Utc::now(),
        }))
        .unwrap()
    }

    #[test]
    fn the_summary_counts_the_sidebar_groups_for_its_filter() {
        let mut state = AppState::new();
        state.local_device_id = Some("local".into());
        state.spaces = vec![space("a", "/a"), space("b", "/b")];
        state.chats = vec![
            chat("run-a", 1, Some("a")),
            chat("run-b", 2, Some("b")),
            chat("ask-new", 3, Some("a")),
            chat("ask-old", 30, Some("a")),
            chat("ask-b", 60, Some("b")),
            chat("idle", 4, Some("a")),
        ];
        state.sessions = vec![
            session("run-a", "working"),
            session("run-b", "working"),
            session("ask-new", "awaitingInput"),
            session("ask-old", "awaitingInput"),
            session("ask-b", "awaitingInput"),
        ];
        let all = canvas_counts(&state, None, Utc::now());
        assert_eq!((all.running, all.needs_you), (2, 3));
        assert_eq!(all.oldest_needs_you.as_deref(), Some("ask-b"));
        assert_eq!(
            summary_parts(&all),
            (Some("2 running".into()), Some("3 need you".into()))
        );
        // Scoped like the sidebar: project a only.
        let a = canvas_counts(&state, Some("a"), Utc::now());
        assert_eq!((a.running, a.needs_you), (1, 2));
        assert_eq!(a.oldest_needs_you.as_deref(), Some("ask-old"));

        // One waiting, none running: singular, and no running part.
        state.sessions = vec![session("ask-new", "awaitingInput")];
        let one = canvas_counts(&state, Some("a"), Utc::now());
        assert_eq!(summary_parts(&one), (None, Some("1 needs you".into())));

        // Nothing running or waiting: no line at all, not "0 running".
        state.sessions.clear();
        let none = canvas_counts(&state, None, Utc::now());
        assert_eq!(summary_parts(&none), (None, None));
    }

    #[gpui::test]
    fn need_you_opens_the_session_that_has_waited_longest(cx: &mut gpui::TestAppContext) {
        struct Host(Entity<Shell>);
        impl Render for Host {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                self.0.update(cx, |shell, cx| {
                    let group = shell.render_canvas_group(1.0, cx);
                    div().size_full().child(
                        div()
                            .relative()
                            .w(px(600.0))
                            .h(px(120.0))
                            .children(group.below),
                    )
                })
            }
        }
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            halterio_editor::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
            settings::init(settings::UiSettings::default(), dir.path(), cx);
        });
        let (host, cx) = cx.add_window_view(|_, cx| {
            Host(cx.new(|cx| {
                let state = cx.new(|_| {
                    let mut state = AppState::new();
                    state.local_device_id = Some("local".into());
                    state.no_project = true;
                    state.chats = vec![chat("ask-new", 2, None), chat("ask-old", 40, None)];
                    state.sessions = vec![
                        session("ask-new", "awaitingInput"),
                        session("ask-old", "awaitingInput"),
                    ];
                    state
                });
                Shell::new(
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
                )
            }))
        });
        let shell = host.read_with(cx, |host, _| host.0.clone());
        cx.update(|window, cx| window.draw(cx).clear());
        assert!(cx.debug_bounds("canvas-summary").is_some());
        let button = cx.debug_bounds("canvas-needs-you").unwrap();
        cx.simulate_click(button.center(), gpui::Modifiers::default());
        shell.read_with(cx, |shell, cx| {
            assert_eq!(
                shell.state.read(cx).selected_chat.as_deref(),
                Some("ask-old")
            );
        });

        // Nothing waiting or running: no line at all.
        shell.update(cx, |shell, cx| {
            shell.state.update(cx, |state, _| {
                state.sessions.clear();
                state.selected_chat = None;
                for chat in &mut state.chats {
                    chat.last_seen_at = chat.last_message_at;
                }
            });
        });
        cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear()
        });
        assert!(cx.debug_bounds("canvas-summary").is_none());
    }
}
