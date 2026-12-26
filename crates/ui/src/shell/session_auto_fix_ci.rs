//! "Fix failing checks" under an open pull request in the session card
//! (docs/IMPROVEMENTS.md, IM4): the pull request's own switch, what the host
//! is doing about it, and why it paused, with one click to resume. The host
//! does the work (`engine::auto_fix_ci`); this only reads the synced
//! preferences and writes the switch.
//!
//! Not for a session on a paired host, as for "Resume after limits": that
//! host's account has the switch, and this device can't read it.

use super::session_info::{info_row, row_glyph};
use super::*;
use halterio_proto::auto_fix_ci::{AutoFixStatus, MAX_ATTEMPTS};
use halterio_proto::capabilities;
use halterio_proto::session_pull_requests::SessionPullRequest;

/// Where the card's labels start: the row's padding, glyph and gap.
const LABEL_INSET: f32 = 9.0 + 16.0 + 8.0;

/// The line under the switch, if the status needs one, and whether it asks
/// for the person.
pub(super) fn status_line(status: &AutoFixStatus) -> Option<(String, bool)> {
    match status {
        AutoFixStatus::Off | AutoFixStatus::Watching => None,
        AutoFixStatus::Waiting => Some((
            "Checks failed. Waiting for the session to finish".into(),
            false,
        )),
        AutoFixStatus::Fixing { attempt } => Some((
            format!("Working on a fix, try {attempt} of {MAX_ATTEMPTS}"),
            false,
        )),
        AutoFixStatus::Paused(reason) => Some((reason.label().to_owned(), true)),
    }
}

impl Shell {
    pub(super) fn session_auto_fix_row(
        &self,
        ix: usize,
        link: &SessionPullRequest,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = self.state.read(cx);
        let open = state
            .chats
            .iter()
            .any(|chat| chat.id == link.session_id && !chat.archived);
        let paired = state.chat_host_supports(&link.session_id, capabilities::DIRECT_LINK_HOST);
        if !open || paired || !link.is_visible() || !link.is_open() {
            return None;
        }
        let status = state.sidebar_preferences.auto_fix_ci.status(link);
        let on = status != AutoFixStatus::Off;
        let line = status_line(&status);
        let paused = matches!(status, AutoFixStatus::Paused(_));
        let op = |on: bool| {
            serde_json::json!({
                "op": "setChatAutoFixCi", "chatId": link.session_id, "url": link.url, "on": on,
            })
        };
        let (toggle, resume) = (op(!on), op(true));
        let accent = theme.accent;
        let switch = div()
            .id(SharedString::from(format!("session-auto-fix-switch-{ix}")))
            .debug_selector(move || format!("session-auto-fix-switch-{ix}"))
            .flex_none()
            .flex()
            .items_center()
            .role(gpui::Role::Switch)
            .aria_label("Fix failing checks")
            .aria_toggled(if on {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .tab_index(0)
            .focus_visible(move |style| style.border_2().border_color(accent))
            .cursor_pointer()
            .child(crate::settings::widgets::toggle_switch(
                theme,
                on,
                format!("session-auto-fix-{ix}"),
            ))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.mutate(toggle.clone(), cx);
            }));
        let title = info_row(
            theme,
            row_glyph(icons::AUTOMATION_WRENCH, theme),
            "Fix failing checks".into(),
        )
        .id(SharedString::from(format!("session-auto-fix-title-{ix}")))
        .text_color(if on { theme.text } else { theme.text_muted })
        .tooltip(crate::settings::widgets::text_tooltip(
            "When the checks fail, ask this session to fix them and push. It never merges.",
        ))
        .child(switch);
        let detail = line.map(|(text, needs_you)| {
            div()
                .flex()
                .flex_row()
                .items_start()
                .gap(px(6.0))
                .pl(px(LABEL_INSET))
                .pr(px(9.0))
                .pb(px(4.0))
                .mt(px(-4.0))
                .text_size(crate::typography::ui_rems(11.5))
                .text_color(if needs_you {
                    theme.warning
                } else {
                    theme.text_muted
                })
                .when(needs_you, |el| {
                    el.child(
                        icon(icons::DANGER_TRIANGLE)
                            .size(px(12.0))
                            .flex_none()
                            .mt(px(1.0))
                            .text_color(theme.warning),
                    )
                })
                .child(div().flex_1().min_w_0().child(SharedString::from(text)))
                .when(paused, |el| {
                    el.child(
                        div()
                            .id(SharedString::from(format!("session-auto-fix-resume-{ix}")))
                            .debug_selector(move || format!("session-auto-fix-resume-{ix}"))
                            .flex_none()
                            .px(px(6.0))
                            .rounded(px(5.0))
                            .text_color(theme.accent)
                            .cursor_pointer()
                            .hover(|style| style.bg(crate::theme::ink(0.08)))
                            .role(gpui::Role::Button)
                            .aria_label("Resume fixing failing checks")
                            .child("Resume")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.mutate(resume.clone(), cx);
                            })),
                    )
                })
        });
        Some(
            div()
                .id(SharedString::from(format!("session-auto-fix-{ix}")))
                .debug_selector(move || format!("session-auto-fix-{ix}"))
                .flex()
                .flex_col()
                .child(title)
                .children(detail)
                .into_any_element(),
        )
    }
}

impl Shell {
    /// Fixture hook (after [`Shell::fixture_session_pull_requests`]): the
    /// open session's open pull request with "Fix failing checks" `off`,
    /// `on`, `waiting`, `fixing` (try 2) or `paused` (the agent didn't push),
    /// with the session card open.
    #[cfg(any(test, feature = "project-palette-fixture"))]
    pub fn fixture_auto_fix_ci(&mut self, what: &str, cx: &mut Context<Self>) {
        use halterio_proto::auto_fix_ci::{
            AutoFixCiPreferences, AutoFixPhase, AutoFixRun, PauseReason, PullRequestAutoFix,
        };
        let head = "4f2c1d9e8b7a6f5e4d3c2b1a0f9e8d7c6b5a4f3e".to_owned();
        let phase = match what {
            "waiting" => Some(AutoFixPhase::Waiting { head: head.clone() }),
            "fixing" => Some(AutoFixPhase::Fixing {
                head: head.clone(),
                sent_at_ms: 1,
            }),
            "paused" => Some(AutoFixPhase::Paused {
                reason: PauseReason::NoPush,
                at_ms: 1,
            }),
            _ => None,
        };
        self.state.update(cx, |state, _| {
            let selected = state.selected_chat.clone().unwrap_or_default();
            state.sidebar_preferences.auto_fix_ci = AutoFixCiPreferences {
                links: vec![PullRequestAutoFix {
                    session_id: selected,
                    url: "https://github.com/acme/fieldnotes/pull/78".into(),
                    on: Some(what != "off"),
                    since_ms: 1,
                    run: phase.map(|phase| AutoFixRun {
                        generation: 1,
                        attempts: 2,
                        asked_head: Some(head),
                        phase,
                    }),
                }],
                ..Default::default()
            };
        });
        self.show_session_info(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::super::panel_interaction_tests::{change, settled, setup};
    use super::*;
    use gpui::TestAppContext;
    use halterio_proto::auto_fix_ci::{
        AutoFixCiPreferences, AutoFixPhase, AutoFixRun, PauseReason, PullRequestAutoFix,
    };
    use halterio_proto::session_pull_requests::PullRequestLinkSource;
    use halterio_proto::{ChangeRequestState, ChangeRequestSummary};

    const URL: &str = "https://github.com/acme/app/pull/12";

    fn link(state: ChangeRequestState) -> SessionPullRequest {
        SessionPullRequest {
            session_id: "a".into(),
            url: URL.into(),
            source: PullRequestLinkSource::Created,
            linked_at_ms: 1,
            summary: Some(ChangeRequestSummary {
                provider: "github".into(),
                number: 12,
                title: "Add the thing".into(),
                url: URL.into(),
                state,
                base_ref: "main".into(),
                head_ref: "feat/thing".into(),
            }),
        }
    }

    #[gpui::test]
    fn the_card_switch_and_resume_write_the_pull_requests_own_switch(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let (out, mut requests) = tokio::sync::mpsc::channel(16);
        let (_replies, inbound) = tokio::sync::mpsc::channel(16);
        let engine = crate::state::EngineHandle::from_test_client(halterio_rpc::RpcClient::new(
            out, inbound,
        ));
        let (_dir, shell, cx) = setup(cx);
        let mut mutations = move || {
            std::iter::from_fn(|| requests.try_recv().ok())
                .map(|request| serde_json::from_str::<serde_json::Value>(&request).unwrap())
                .filter(|request| request["method"] == halterio_rpc::methods::MUTATE)
                .map(|request| request["params"].clone())
                .collect::<Vec<_>>()
        };
        change(&shell, cx, |shell, _, cx| {
            shell.state.update(cx, |state, cx| {
                state.set_test_engine(engine);
                state.sidebar_preferences.pull_requests = vec![link(ChangeRequestState::Merged)];
                cx.notify();
            });
            shell.show_session_info(cx);
        });
        settled(&shell, cx);
        // A merged pull request has nothing left to fix.
        assert!(cx.debug_bounds("session-pull-request-0").is_some());
        assert!(cx.debug_bounds("session-auto-fix-switch-0").is_none());

        change(&shell, cx, |shell, _, cx| {
            shell.state.update(cx, |state, cx| {
                state.sidebar_preferences.pull_requests = vec![link(ChangeRequestState::Open)];
                cx.notify();
            });
        });
        settled(&shell, cx);
        let switch = cx.debug_bounds("session-auto-fix-switch-0").unwrap();
        assert!(cx.debug_bounds("session-auto-fix-resume-0").is_none());
        cx.simulate_click(switch.center(), Default::default());
        settled(&shell, cx);
        let sent = mutations();
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0]["op"], "setChatAutoFixCi");
        assert_eq!(sent[0]["chatId"], "a");
        assert_eq!(sent[0]["url"], URL);
        assert_eq!(sent[0]["on"], true, "off by default, so this turns it on");

        // Paused: the reason and one click to resume.
        change(&shell, cx, |shell, _, cx| {
            shell.state.update(cx, |state, cx| {
                state.sidebar_preferences.auto_fix_ci = AutoFixCiPreferences {
                    links: vec![PullRequestAutoFix {
                        session_id: "a".into(),
                        url: URL.into(),
                        on: Some(true),
                        since_ms: 3,
                        run: Some(AutoFixRun {
                            generation: 3,
                            attempts: 3,
                            asked_head: None,
                            phase: AutoFixPhase::Paused {
                                reason: PauseReason::OutOfAttempts,
                                at_ms: 4,
                            },
                        }),
                    }],
                    ..Default::default()
                };
                cx.notify();
            });
        });
        settled(&shell, cx);
        let resume = cx.debug_bounds("session-auto-fix-resume-0").unwrap();
        cx.simulate_click(resume.center(), Default::default());
        settled(&shell, cx);
        let sent = mutations();
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(
            (&sent[0]["op"], &sent[0]["on"]),
            (&"setChatAutoFixCi".into(), &true.into())
        );
    }

    #[test]
    fn only_progress_and_pauses_get_a_line() {
        assert_eq!(status_line(&AutoFixStatus::Off), None);
        assert_eq!(status_line(&AutoFixStatus::Watching), None);
        assert_eq!(
            status_line(&AutoFixStatus::Fixing { attempt: 2 }),
            Some(("Working on a fix, try 2 of 3".into(), false))
        );
        assert_eq!(
            status_line(&AutoFixStatus::Paused(PauseReason::NoPush)),
            Some(("Paused: the agent didn’t push a fix".into(), true))
        );
    }
}
