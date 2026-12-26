use halterio_proto::automations::AutomationsSnapshot;

use super::*;
use crate::state::AppState;

fn windows(prefers_full_access: bool) -> LevelSupport {
    LevelSupport {
        agents: Vec::new(),
        prefers_full_access,
        windows: true,
    }
}

fn mac() -> LevelSupport {
    LevelSupport {
        agents: vec![HarnessId::ClaudeCode, HarnessId::Codex],
        ..LevelSupport::default()
    }
}

fn scheduled(harness: HarnessId) -> Automation {
    let mut a = Draft::blank("web".into(), harness);
    a.id = "aut_1".into();
    a.name = "Audit".into();
    a
}

/// The computer that runs it says which agents hold a level; the app's own
/// guess stands in only for an engine that doesn't.
#[test]
fn the_computer_says_which_agents_hold_a_level() {
    for harness in [HarnessId::ClaudeCode, HarnessId::Codex] {
        assert!(
            holds(Some(&mac()), harness, true),
            "a Mac's list, read on Windows"
        );
        assert!(!holds(Some(&windows(false)), harness, false));
        assert!(holds(None, harness, false));
        assert!(
            !holds(None, harness, true),
            "{harness:?} holds nothing on Windows"
        );
    }
    assert!(!holds(Some(&mac()), HarnessId::Cursor, false));
}

#[test]
fn the_strip_never_suggests_what_doesnt_help() {
    let a = scheduled(HarnessId::ClaudeCode);
    let unheld = of_draft(&a, &windows(false), None).unwrap();
    assert!(unheld.needs_choice());
    let text = strip_text(&a, &unheld, Some(&windows(false)));
    assert_eq!(
        text,
        "Claude Code’s sandbox doesn’t run on Windows, so its runs can’t be held to Read only. \
         A run would have full access to this computer."
    );
    // Where some agents hold one, they are named, never the chosen one.
    let cursor = scheduled(HarnessId::Cursor);
    let unheld = of_draft(&cursor, &mac(), None).unwrap();
    let text = strip_text(&cursor, &unheld, Some(&mac()));
    assert!(text.ends_with("Or pick Claude Code or Codex."), "{text}");
    assert_eq!(of_draft(&a, &mac(), None), None);

    let settings = of_draft(&a, &windows(true), None).unwrap();
    assert_eq!(settings.runs, UnheldRuns::Settings);
    assert!(strip_text(&a, &settings, None).contains("Settings → General"));
}

fn page(cx: &mut gpui::TestAppContext, levels: LevelSupport) -> gpui::Entity<AutomationsPage> {
    let state = cx.new(|_| {
        let mut s = AppState::new();
        s.local_device_id = Some("local".into());
        s
    });
    let automation = scheduled(HarnessId::ClaudeCode);
    let unheld = of_draft(&automation, &levels, None);
    let snapshot = AutomationsSnapshot {
        automations: vec![AutomationView {
            error: unheld.as_ref().map(|u| u.waiting_text(&automation)),
            automation,
            next_run_at: None,
            last_run: None,
            activity: Vec::new(),
            consecutive_failures: 0,
            running: 0,
            queued: 0,
            project_name: None,
            stopped: None,
            webhook_calls: Vec::new(),
            unheld,
        }],
        levels: Some(levels),
        ..Default::default()
    };
    cx.new(|cx| AutomationsPage::fixture(state, snapshot, Vec::new(), cx))
}

#[gpui::test]
fn a_saved_automation_asks_at_the_top_and_the_choice_goes_in_the_form(
    cx: &mut gpui::TestAppContext,
) {
    let page = page(cx, windows(false));
    page.update(cx, |page, cx| {
        page.open_automation("aut_1", cx);
        let (_, unheld, saved) = page.open_unheld(cx).unwrap();
        assert!(saved && unheld.needs_choice());
        page.choose_full_access(true, cx);
        let a = page.draft.as_ref().unwrap().to_automation(cx).unwrap();
        assert!(a.action.allow_full_access);
        assert_eq!(page.open_unheld(cx).unwrap().1.runs, UnheldRuns::Allowed);
        // Outside text next to it asks again; another schedule doesn't.
        page.add_trigger("schedule", cx);
        assert_eq!(page.open_unheld(cx).unwrap().1.runs, UnheldRuns::Allowed);
        page.add_trigger("opened", cx);
        let (a, unheld, _) = page.open_unheld(cx).unwrap();
        assert!(unheld.needs_choice());
        assert!(strip_text(&a, &unheld, None).contains("could steer the agent"));
        // Chosen with the outside text in view, it stays.
        page.choose_full_access(true, cx);
        page.add_trigger("branch", cx);
        assert_eq!(page.open_unheld(cx).unwrap().1.runs, UnheldRuns::Allowed);
    });
}

#[gpui::test]
fn where_the_agent_holds_its_level_nothing_is_asked(cx: &mut gpui::TestAppContext) {
    let page = page(cx, mac());
    page.update(cx, |page, cx| {
        page.open_automation("aut_1", cx);
        assert!(page.open_unheld(cx).is_none());
        assert!(page.holds_level(HarnessId::Codex));
        page.add_trigger("opened", cx);
        assert!(page.open_unheld(cx).is_none());
    });
}

#[test]
fn a_proposal_says_what_approving_it_leads_to() {
    let mut change: PendingChange = serde_json::from_value(serde_json::json!({
        "id": "chg_1",
        "proposed": scheduled(HarnessId::ClaudeCode),
        "createdAt": "2026-12-23T10:00:00Z",
    }))
    .unwrap();
    assert_eq!(pending_text(&change), None);
    change.unheld = of_draft(&change.proposed, &windows(false), None);
    let text = pending_text(&change).unwrap();
    assert!(text.contains("After you approve it, it waits"), "{text}");
}
