//! A bug's proposal of another bug (docs/design/hive.md §7), drawn as a card
//! in the bug's transcript: the face, the name, what it is for, where it
//! would work, and one button. The button opens the New bug dialog filled in
//! (`Shell::open_proposed_bug`); nothing is made until the person presses
//! Create there. Once a bug of that name has joined the Hive, the button
//! opens it instead.
//!
//! Everything on the card came from an agent: it is shown as text, clipped
//! (`halterio_doc::hive_proposal::Proposal::clipped`), never run.

use gpui::{AnyElement, Context, FontWeight, SharedString, div, prelude::*, px};
use halterio_doc::hive_proposal::Proposal;
use halterio_proto::hive::{HiveBug, Species};

use super::{Transcript, TranscriptEvent};
use crate::shell::HiveFace;
use crate::state::AppState;
use crate::theme::Theme;

/// One `hiveProposal` part, ready to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct ProposalCard {
    pub part_id: SharedString,
    /// When the proposal was made, epoch millis: a bug of its name that
    /// joined the Hive after it is the one the person made from it.
    pub created_at: i64,
    pub proposal: Proposal,
}

/// The card's first line: who proposes.
pub(crate) fn title_line(proposer: Option<&str>) -> String {
    match proposer.map(str::trim).filter(|name| !name.is_empty()) {
        Some(name) => format!("{name} proposes a new bug"),
        None => "A new bug for the Hive".to_owned(),
    }
}

/// "Works in api, web and acme/site", or "No projects picked yet".
pub(crate) fn works_in(names: &[String]) -> String {
    match names {
        [] => "No projects picked yet".to_owned(),
        [one] => format!("Works in {one}"),
        [rest @ .., last] => format!("Works in {} and {last}", rest.join(", ")),
    }
}

/// What the card calls the proposal's projects: their names here, "a
/// project on another computer" for one this view doesn't know, then the
/// GitHub repositories as `owner/name`.
pub(crate) fn place_names(state: &AppState, proposal: &Proposal) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut unknown = 0usize;
    for id in &proposal.space_ids {
        match state.space_row(id) {
            Some(space) => {
                let name = state.representative_space(space).display_name().to_owned();
                if !names.contains(&name) {
                    names.push(name);
                }
            }
            None => unknown += 1,
        }
    }
    match unknown {
        0 => {}
        1 => names.push("a project on another computer".to_owned()),
        n => names.push(format!("{n} projects on other computers")),
    }
    names.extend(proposal.github_repos.iter().cloned());
    names
}

/// The bug made from a proposal: one in the Hive named `name` that joined
/// at or after `since_ms`.
pub(crate) fn made_bug(state: &AppState, name: &str, since_ms: i64) -> Option<HiveBug> {
    let name = name.trim().to_lowercase();
    state
        .sidebar_preferences
        .hive
        .iter()
        .filter(|bug| bug.created_at.timestamp_millis() >= since_ms)
        .find(|bug| {
            state.chats.iter().any(|chat| {
                chat.id == bug.session_id
                    && chat
                        .title
                        .as_deref()
                        .is_some_and(|title| title.trim().to_lowercase() == name)
            })
        })
        .cloned()
}

/// The proposing bug's name: the session's, or its bug's when the session
/// is one of a bug's other conversations (H13).
fn proposer(state: &AppState, chat_id: &str) -> Option<String> {
    let bug_id = state
        .sidebar_preferences
        .hive_threads
        .iter()
        .find(|thread| thread.session_id == chat_id)
        .map_or(chat_id, |thread| thread.bug_id.as_str());
    state
        .chats
        .iter()
        .find(|chat| chat.id == bug_id)
        .and_then(|chat| chat.title.clone())
}

impl Transcript {
    pub(super) fn render_hive_proposal(
        &self,
        card: &ProposalCard,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (title, places, made) = {
            let state = self.state.read(cx);
            (
                title_line(
                    self.chat_id
                        .as_deref()
                        .and_then(|chat| proposer(state, chat))
                        .as_deref(),
                ),
                works_in(&place_names(state, &card.proposal)),
                made_bug(state, &card.proposal.name, card.created_at)
                    .map(|bug| (bug.session_id.clone(), HiveFace::of(&bug))),
            )
        };
        let proposal = &card.proposal;
        // Once the bug is made, the face the person gave it.
        let face = made.as_ref().map_or_else(
            || {
                HiveFace::from(
                    proposal
                        .species
                        .as_deref()
                        .map(Species::parse)
                        .unwrap_or_default(),
                )
            },
            |(_, face)| *face,
        );
        let id = format!("hive-proposal-create-{}", card.part_id);
        let label = match &made {
            Some(_) => format!("Open {}", proposal.name),
            None => "Review and create…".to_owned(),
        };
        let event = match made {
            Some((chat_id, _)) => TranscriptEvent::OpenChat { chat_id },
            None => TranscriptEvent::ReviewProposedBug {
                proposal: proposal.clone(),
            },
        };
        let button = crate::settings::widgets::action_button(
            theme,
            crate::settings::widgets::ActionTone::Filled,
        )
        .id(SharedString::from(id.clone()))
        .debug_selector(move || id.clone())
        .role(gpui::Role::Button)
        .on_click(cx.listener(move |_, _: &gpui::ClickEvent, _, cx| {
            cx.stop_propagation();
            cx.emit(event.clone());
        }))
        .child(label);

        let accent = theme.accent;
        let body = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .min_w_0()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(crate::typography::ui_rems(14.0))
                    .text_color(theme.text)
                    .child(proposal.name.clone()),
            )
            .children(proposal.purpose.clone().map(|purpose| {
                div()
                    .min_w_0()
                    .text_size(crate::typography::ui_rems(13.0))
                    .text_color(theme.text_muted)
                    .child(purpose)
            }))
            .child(
                div()
                    .pt(px(4.0))
                    .min_w_0()
                    .flex()
                    .items_start()
                    .gap(px(6.0))
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child(
                        div().flex_none().pt(px(2.0)).child(
                            crate::icons::icon(crate::icons::FOLDER)
                                .size(px(12.0))
                                .text_color(theme.text_muted.opacity(0.8)),
                        ),
                    )
                    .child(div().min_w_0().child(places)),
            );

        div()
            .py(px(6.0))
            .w_full()
            .min_w_0()
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(accent.opacity(0.22))
                    .bg(accent.opacity(0.06))
                    .px(px(12.0))
                    .py(px(10.0))
                    .text_size(px(12.0))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_muted)
                            .child(title),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .items_start()
                            .gap(px(10.0))
                            .child(face.plate(36.0, 3.0, None))
                            .child(body),
                    )
                    .child(div().flex().justify_end().child(button)),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Entity, Render, Window};
    use std::cell::RefCell;
    use std::rc::Rc;

    fn chat(id: &str, title: &str) -> halterio_proto::Chat {
        serde_json::from_value(serde_json::json!({
            "id": id, "title": title, "deviceId": "local", "spaceId": "web",
            "archived": false, "createdAt": "2026-11-20T00:00:00Z",
        }))
        .unwrap()
    }

    fn bug(id: &str, at: chrono::DateTime<chrono::Utc>) -> halterio_proto::hive::HiveBug {
        serde_json::from_value(serde_json::json!({
            "sessionId": id, "species": "ant", "createdAt": at,
        }))
        .unwrap()
    }

    struct CardFixture(Entity<Transcript>, ProposalCard);

    impl Render for CardFixture {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let card = self.1.clone();
            self.0.update(cx, |transcript, cx| {
                transcript.render_hive_proposal(&card, &Theme::dark(), cx)
            })
        }
    }

    /// The card's button asks the shell for New bug, filled in; once a bug
    /// of that name joined the Hive after the card, it opens that bug.
    #[gpui::test]
    fn the_cards_button_reviews_the_proposal_then_opens_the_bug(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            halterio_editor::init(cx);
            cx.set_global(Theme::dark());
            crate::settings::init(crate::settings::UiSettings::default(), dir.path(), cx);
        });
        let state = cx.new(|_| AppState::new());
        let earlier = chrono::Utc::now() - chrono::Duration::hours(1);
        state.update(cx, |state, _| {
            state.chats = vec![chat("bug", "Checkout"), chat("old", "Release notes")];
            // A bug of that name from before the card isn't the one made from it.
            state.sidebar_preferences.hive = vec![bug("bug", earlier), bug("old", earlier)];
        });
        let transcript = cx.new(|cx| {
            let mut transcript = Transcript::new(state.clone(), cx);
            transcript.chat_id = Some("bug".into());
            transcript
        });
        let events: Rc<RefCell<Vec<TranscriptEvent>>> = Rc::default();
        let seen = events.clone();
        cx.update(|cx| {
            cx.subscribe(&transcript, move |_, event: &TranscriptEvent, _| {
                seen.borrow_mut().push(event.clone())
            })
            .detach()
        });
        let proposal = Proposal::validate(
            "Release notes",
            Some("Writes the release notes"),
            Some("moth"),
            &["web".into()],
            &[],
        )
        .unwrap();
        let card = ProposalCard {
            part_id: "p1".into(),
            created_at: (earlier + chrono::Duration::minutes(5)).timestamp_millis(),
            proposal: proposal.clone(),
        };
        let (view, cx) = cx.add_window_view(|_, _| CardFixture(transcript.clone(), card.clone()));
        cx.run_until_parked();
        let button = cx
            .debug_bounds("hive-proposal-create-p1")
            .expect("the button");
        cx.simulate_click(button.center(), gpui::Modifiers::default());
        match events.borrow().as_slice() {
            [TranscriptEvent::ReviewProposedBug { proposal: sent }] => assert_eq!(sent, &proposal),
            other => panic!("expected a review: {other:?}"),
        }
        assert_eq!(
            state.read_with(cx, |state, _| made_bug(
                state,
                "Release notes",
                card.created_at
            )),
            None
        );

        // The person made it: a bug named so joined after the card.
        state.update(cx, |state, _| {
            state.chats.push(chat("made", "release NOTES"));
            state
                .sidebar_preferences
                .hive
                .push(bug("made", chrono::Utc::now()));
        });
        view.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        let button = cx
            .debug_bounds("hive-proposal-create-p1")
            .expect("the button");
        cx.simulate_click(button.center(), gpui::Modifiers::default());
        match events.borrow().as_slice() {
            [_, TranscriptEvent::OpenChat { chat_id }] => assert_eq!(chat_id, "made"),
            other => panic!("expected the bug to open: {other:?}"),
        }
        state.read_with(cx, |state, _| {
            assert_eq!(
                title_line(proposer(state, "bug").as_deref()),
                "Checkout proposes a new bug"
            );
            assert_eq!(
                works_in(&place_names(state, &proposal)),
                "Works in a project on another computer"
            );
        });
    }

    #[test]
    fn the_projects_line_reads_as_a_sentence() {
        let names = |list: &[&str]| list.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(works_in(&[]), "No projects picked yet");
        assert_eq!(works_in(&names(&["api"])), "Works in api");
        assert_eq!(works_in(&names(&["api", "web"])), "Works in api and web");
        assert_eq!(
            works_in(&names(&["api", "web", "acme/site"])),
            "Works in api, web and acme/site"
        );
        assert_eq!(title_line(Some("Checkout")), "Checkout proposes a new bug");
        assert_eq!(title_line(Some("  ")), "A new bug for the Hive");
        assert_eq!(title_line(None), "A new bug for the Hive");
    }
}
