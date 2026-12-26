//! An automation that messages a session (`message_chat`): a bug's timer
//! (H8, docs/design/hive.md §6, "Schedule"). The editor shows the message
//! and whom it goes to instead of the agent, its checkout and permissions:
//! the run is a turn in that session, on its own agent and sandbox.
//!
//! A bug's Overview opens the page here: a new timer for the bug
//! ([`AutomationsPage::open_new_message`]), one of its timers
//! ([`AutomationsPage::open_automation_on`], on this computer or a Cloud
//! computer), or the changes waiting for approval.

use gpui::{AnyElement, Context, div, prelude::*, px};
use halterio_proto::HarnessId;
use halterio_proto::automations::AutomationsSnapshot;

use super::editor::Draft;
use super::{AutomationsPage, Tab, View};
use crate::icons;
use crate::settings::widgets;
use crate::state::AppState;
use crate::theme::Theme;

/// What the editor calls the session `chat_id`: a bug by its name, any
/// other session by its title. `None` for a session this app doesn't know.
pub(super) fn target_name(state: &AppState, chat_id: &str) -> Option<(String, bool)> {
    let chat = state.chats.iter().find(|chat| chat.id == chat_id)?;
    let bug = halterio_proto::hive::bug(&state.sidebar_preferences.hive, chat_id).is_some();
    let fallback = if bug { "New bug" } else { "New session" };
    let name = crate::transcript::single_line(chat.title.as_deref().unwrap_or(fallback));
    Some((name, bug))
}

/// The read-only row under the message: whom it goes to. Pure.
pub(super) fn target_line(target: Option<&(String, bool)>) -> String {
    match target {
        Some((name, true)) => format!("Messages {name} in its own session"),
        Some((name, false)) => format!("Messages {name}"),
        None => "Messages a session".into(),
    }
}

/// The message's placeholder. Pure.
pub(super) fn prompt_placeholder(target: Option<&(String, bool)>) -> String {
    let who = target.map_or("it", |(name, _)| name.as_str());
    format!(
        "What should {who} do each time? For example: look over the crew and tell me what’s stuck."
    )
}

/// Shown when a bug's Overview asks for the page while an automation has
/// changes that aren't saved.
pub(super) const UNSAVED_NOTICE: &str =
    "This automation has changes that aren’t saved. Save it or go back, then try again.";

/// Whether the form differs from what it opened with: a new draft no one
/// has touched yet is not edited (unlike `Draft::dirty`, which counts every
/// unsaved draft).
pub(super) fn edited(d: &Draft, cx: &gpui::App) -> bool {
    let mut base = d.base.clone();
    for tool in &mut base.tools {
        tool.ready = false;
    }
    if !base
        .triggers
        .contains(&halterio_proto::automations::Trigger::Manual)
    {
        base.triggers.push(halterio_proto::automations::Trigger::Manual);
    }
    d.to_automation(cx).map_or(true, |a| a != base)
}

/// Whether saving `a` needs the editor's Full access confirmation. A
/// `message_chat` run uses its session's own sandbox, never the action's,
/// and the form hides the confirmation for it: an agent-made timer that
/// carries `danger-full-access` must still save (the engine lets it, as its
/// stored copy already had it). Pure.
pub(super) fn asks_full_access(a: &halterio_proto::automations::Automation) -> bool {
    a.action.full_access() && a.action.kind != halterio_proto::automations::ActionKind::MessageChat
}

impl AutomationsPage {
    /// This computer's automations, as last streamed.
    pub(crate) fn local_snapshot(&self) -> Option<&AutomationsSnapshot> {
        self.local.as_ref()
    }

    /// Tests: `snapshot` arrives as this computer's stream would bring it.
    #[cfg(test)]
    pub(crate) fn test_local_snapshot(
        &mut self,
        snapshot: AutomationsSnapshot,
        cx: &mut Context<Self>,
    ) {
        self.apply(None, snapshot, cx);
    }

    /// A new timer that messages `chat_id` (in project `project`), on
    /// `target` (a Cloud computer's device id; `None`: this computer).
    pub(crate) fn open_new_message(
        &mut self,
        target: Option<String>,
        chat_id: String,
        project: String,
        harness: HarnessId,
        cx: &mut Context<Self>,
    ) {
        if self.keeps_draft(&target, None, cx) {
            return;
        }
        self.set_target(target, cx);
        let base = halterio_proto::hive_schedule::message_chat_draft(
            &chat_id,
            &project,
            harness,
            &super::editor::local_tz(),
        );
        self.reset_menus();
        self.draft = Some(Draft::new(base, false, cx));
        self.view = View::Automation;
        self.opening = None;
        self.error = None;
        self.notice = None;
        self.scroll.reset();
        cx.notify();
    }

    /// Automation `id` on `target`, opened once its snapshot is there (a
    /// Cloud computer's comes over its watch).
    pub(crate) fn open_automation_on(
        &mut self,
        target: Option<String>,
        id: &str,
        cx: &mut Context<Self>,
    ) {
        if self.keeps_draft(&target, Some(id), cx) {
            return;
        }
        self.set_target(target, cx);
        if self.view_of(id).is_some() {
            self.opening = None;
            self.open_automation(id, cx);
        } else {
            self.opening = Some(id.to_owned());
        }
    }

    /// The overview on `target`, where changes agents proposed wait.
    pub(crate) fn open_overview_on(&mut self, target: Option<String>, cx: &mut Context<Self>) {
        if self.keeps_draft(&target, None, cx) {
            return;
        }
        self.set_target(target, cx);
        self.opening = None;
        self.back(cx);
        self.tab = Tab::Yours;
    }

    /// An automation being written or changed stays when a bug's Overview
    /// opens the page from out of its sight: the page shows it with a
    /// notice instead of dropping it. `wanted` is the automation asked for
    /// (that one, already open, just shows). True when the draft was kept.
    pub(super) fn keeps_draft(
        &mut self,
        target: &Option<String>,
        wanted: Option<&str>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(d) = self.draft.as_ref() else {
            return false;
        };
        let same = wanted.is_some() && d.id() == wanted && self.target == *target;
        if !same && !edited(d, cx) {
            return false;
        }
        self.opening = None;
        self.view = View::Automation;
        if !same {
            self.notice = Some(UNSAVED_NOTICE.into());
        }
        cx.notify();
        true
    }

    /// The automation [`Self::open_automation_on`] waits for, once the
    /// shown device's snapshot has it.
    pub(super) fn open_waiting(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.opening.clone() else {
            return;
        };
        if self.view_of(&id).is_some() {
            self.opening = None;
            self.open_automation(&id, cx);
        }
    }

    /// The Message section of a `message_chat` automation: the message,
    /// then whom it goes to.
    pub(super) fn render_message(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(d) = self.draft.as_ref() else {
            return div().into_any_element();
        };
        let prompt = d.prompt_input().clone();
        let target = d
            .message_chat()
            .and_then(|chat| target_name(self.state.read(cx), chat));
        let placeholder = prompt_placeholder(target.as_ref());
        // Once per draft: the input is new with every draft.
        let key = (prompt.entity_id(), placeholder.clone());
        if self.message_placeholder.as_ref() != Some(&key) {
            self.message_placeholder = Some(key);
            prompt.update(cx, |input, cx| input.set_placeholder(placeholder, cx));
        }
        let tint = theme.text_muted;
        widgets::section_card(theme)
            .mt(px(0.0))
            .child(
                div()
                    .px(px(16.0))
                    .pt(px(14.0))
                    .pb(px(6.0))
                    .min_h(px(120.0))
                    .child(prompt),
            )
            .child(
                div()
                    .id("automation-message-target")
                    .debug_selector(|| "automation-message-target".into())
                    .mx(px(16.0))
                    .py(px(10.0))
                    .border_t_1()
                    .border_color(widgets::row_divider(theme))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .text_size(crate::typography::ui_rems(13.0))
                    .text_color(theme.text_muted)
                    .child(
                        icons::icon(icons::CHAT_ROUND_LINE)
                            .size(px(14.0))
                            .text_color(tint),
                    )
                    .child(target_line(target.as_ref())),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_editor_says_whom_the_message_goes_to() {
        let bug = ("Checkout".to_string(), true);
        let session = ("Fix the totals".to_string(), false);
        assert_eq!(
            target_line(Some(&bug)),
            "Messages Checkout in its own session"
        );
        assert_eq!(target_line(Some(&session)), "Messages Fix the totals");
        assert_eq!(target_line(None), "Messages a session");
        assert_eq!(
            prompt_placeholder(Some(&bug)),
            "What should Checkout do each time? For example: look over the crew and tell me what’s stuck."
        );
    }

    fn page(cx: &mut gpui::TestAppContext) -> gpui::Entity<AutomationsPage> {
        let state = cx.new(|_| {
            let mut s = AppState::new();
            s.local_device_id = Some("local".into());
            s.spaces = vec![
                serde_json::from_value(serde_json::json!({
                    "id": "web", "deviceId": "local", "path": "/p/web",
                    "createdAt": "2026-11-01T00:00:00Z",
                }))
                .unwrap(),
            ];
            s.chats = vec![
                serde_json::from_value(serde_json::json!({
                    "id": "bug", "title": "Checkout", "deviceId": "local", "spaceId": "web",
                    "archived": false, "createdAt": "2026-11-01T00:00:00Z",
                }))
                .unwrap(),
            ];
            s
        });
        cx.new(|cx| AutomationsPage::fixture(state, AutomationsSnapshot::default(), Vec::new(), cx))
    }

    #[gpui::test]
    fn a_new_timer_for_a_bug_keeps_its_action_through_the_form(cx: &mut gpui::TestAppContext) {
        let page = page(cx);
        page.update(cx, |page, cx| {
            page.open_new_message(None, "bug".into(), "web".into(), HarnessId::ClaudeCode, cx);
            let d = page.draft.as_ref().unwrap();
            assert!(d.messages());
            assert!(d.dirty(cx), "a new timer waits for Save");
            let a = d.to_automation(cx).unwrap();
            assert_eq!(
                a.action.kind,
                halterio_proto::automations::ActionKind::MessageChat
            );
            assert_eq!(a.action.chat.as_deref(), Some("bug"));
            assert_eq!(a.project_id, "web");
            assert_eq!(a.action.auto_approve, Some(true));
            assert!(
                a.triggers.contains(&halterio_proto::automations::Trigger::Manual),
                "Test and Run now work"
            );
        });
    }

    #[gpui::test]
    fn a_saved_timer_opens_unchanged(cx: &mut gpui::TestAppContext) {
        let page = page(cx);
        page.update(cx, |page, cx| {
            let mut saved = halterio_proto::hive_schedule::message_chat_draft(
                "bug",
                "web",
                HarnessId::ClaudeCode,
                "Europe/Zurich",
            );
            saved.id = "aut_1".into();
            saved.name = "Morning check".into();
            saved.action.prompt = "Look over the crew.".into();
            saved
                .triggers
                .push(halterio_proto::automations::Trigger::Manual);
            page.draft = Some(Draft::new(saved.clone(), true, cx));
            let d = page.draft.as_ref().unwrap();
            assert!(!d.dirty(cx), "nothing to save right after opening");
            assert_eq!(d.to_automation(cx).unwrap().action, saved.action);
        });
    }

    /// H14: the look-around's check shows in the form and survives a save;
    /// a timer saved without one asks nothing.
    #[gpui::test]
    fn a_message_timer_saved_with_a_check_shows_it(cx: &mut gpui::TestAppContext) {
        let page = page(cx);
        page.update(cx, |page, cx| {
            let mut saved = halterio_proto::hive::look_around_automation(
                "Checkout",
                "bug",
                "web",
                HarnessId::ClaudeCode,
                "UTC",
            );
            saved.id = "aut_1".into();
            page.draft = Some(Draft::new(saved.clone(), true, cx));
            let d = page.draft.as_ref().unwrap();
            assert!(d.messages() && d.shows_check());
            assert_eq!(d.to_automation(cx).unwrap().preflight, saved.preflight);

            let mut plain = saved;
            plain.preflight = None;
            page.draft = Some(Draft::new(plain, true, cx));
            assert!(!page.draft.as_ref().unwrap().shows_check());
        });
    }

    #[test]
    fn a_message_timer_with_full_access_saves_without_the_hidden_confirmation() {
        use halterio_proto::SandboxLevel;
        use halterio_proto::automations::ActionKind;
        let mut timer = halterio_proto::hive_schedule::message_chat_draft(
            "bug",
            "web",
            HarnessId::ClaudeCode,
            "UTC",
        );
        timer.action.sandbox = Some(SandboxLevel::DangerFullAccess);
        assert!(timer.action.full_access());
        assert!(
            !asks_full_access(&timer),
            "its run uses the session’s own sandbox"
        );
        timer.action.kind = ActionKind::NewChat;
        assert!(asks_full_access(&timer), "a new session’s run still asks");
    }

    #[gpui::test]
    fn the_overview_keeps_an_automation_with_unsaved_changes(cx: &mut gpui::TestAppContext) {
        let page = page(cx);
        page.update(cx, |page, cx| {
            page.open_new_message(None, "bug".into(), "web".into(), HarnessId::ClaudeCode, cx);
            let first = page.draft.as_ref().unwrap().prompt_input().entity_id();
            assert!(!edited(page.draft.as_ref().unwrap(), cx), "untouched");
            // Untouched, a second "Add…" just starts again.
            page.open_new_message(None, "bug".into(), "web".into(), HarnessId::ClaudeCode, cx);
            let second = page.draft.as_ref().unwrap().prompt_input().clone();
            assert_ne!(second.entity_id(), first);
            assert!(page.notice.is_none());

            second.update(cx, |input, cx| input.set_text("Look over the crew.", cx));
            assert!(edited(page.draft.as_ref().unwrap(), cx));
            page.open_new_message(None, "bug".into(), "web".into(), HarnessId::ClaudeCode, cx);
            assert_eq!(
                page.draft.as_ref().unwrap().prompt_input().entity_id(),
                second.entity_id(),
                "the typed message stays"
            );
            assert_eq!(page.notice.as_deref(), Some(UNSAVED_NOTICE));
            page.open_overview_on(None, cx);
            page.open_automation_on(Some("cc".into()), "aut_1", cx);
            assert!(page.draft.is_some() && page.view == View::Automation);
            assert!(page.target.is_none() && page.opening.is_none());
        });
    }

    #[gpui::test]
    fn a_timer_on_a_cloud_computer_opens_once_its_list_arrives(cx: &mut gpui::TestAppContext) {
        let page = page(cx);
        page.update(cx, |page, cx| {
            page.open_automation_on(Some("cc".into()), "aut_1", cx);
            assert!(page.draft.is_none(), "its list isn’t here yet");
            let mut timer = halterio_proto::hive_schedule::message_chat_draft(
                "bug",
                "web",
                HarnessId::ClaudeCode,
                "UTC",
            );
            timer.id = "aut_1".into();
            timer.name = "Morning check".into();
            let snapshot = AutomationsSnapshot {
                automations: vec![halterio_proto::automations::AutomationView {
                    automation: timer,
                    next_run_at: None,
                    last_run: None,
                    activity: Vec::new(),
                    error: None,
                    consecutive_failures: 0,
                    running: 0,
                    queued: 0,
                    project_name: None,
                    stopped: None,
                    webhook_calls: Vec::new(),
                    unheld: None,
                }],
                ..Default::default()
            };
            page.apply(Some("cc".into()), snapshot, cx);
            assert_eq!(page.draft.as_ref().and_then(|d| d.id()), Some("aut_1"));
            assert!(page.view == View::Automation);
        });
    }
}
