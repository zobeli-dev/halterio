//! Refusals and who may widen a run its agent can't hold (AG-4, DAN-118,
//! DAN-120). Cursor holds no level on any OS, so it stands in for Claude
//! Code and Codex on Windows.

use halterio_proto::SANDBOX_ENFORCED_ENV;
use halterio_proto::run_errors::{LevelProblem, level_problem};

use super::*;

const READ: SandboxLevel = SandboxLevel::ReadOnly;
const EDIT: SandboxLevel = SandboxLevel::WorkspaceWrite;
const FULL: SandboxLevel = SandboxLevel::DangerFullAccess;

fn request(sandbox: SandboxLevel) -> RunRequest {
    serde_json::from_value(serde_json::json!({
        "prompt": "p", "model": null, "reasoning": null, "cwd": "/w",
        "sandbox": sandbox, "resume": null,
    }))
    .unwrap()
}

fn marked(sandbox: SandboxLevel) -> RunRequest {
    let mut request = request(sandbox);
    request.env.insert(SANDBOX_ENFORCED_ENV.into(), "1".into());
    request
}

fn cursor() -> halterio_harness::CursorHarness {
    halterio_harness::CursorHarness::new()
}

fn others(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| name.to_string()).collect()
}

/// AG-4: "Read only" (and a marked "Can edit") on a harness that holds
/// no level is refused; full access and plain chats run.
#[test]
fn a_level_the_harness_cant_hold_is_refused() {
    let cursor = cursor();
    let mock = halterio_harness::mock::MockHarness { script: Vec::new() };
    let ro = request(READ);
    let refused = unenforced_refusal(&ro, &cursor)
        .expect("refused")
        .refusal(&cursor, &[]);
    assert!(
        refused.starts_with("Cursor doesn’t enforce a sandbox"),
        "{refused}"
    );
    assert!(refused.contains("Read only"));
    assert_eq!(unenforced_refusal(&ro, &mock), None);
    assert_eq!(
        unenforced_refusal(&request(EDIT), &cursor),
        None,
        "a plain chat"
    );
    assert!(
        unenforced_refusal(&marked(EDIT), &cursor)
            .unwrap()
            .refusal(&cursor, &[])
            .contains("Can edit")
    );
    assert_eq!(unenforced_refusal(&request(FULL), &cursor), None);
}

/// DAN-118: a level the person chose gets the wording the apps offer
/// Full access for; a session the host holds to its level says so, gets no
/// offer, and is told what does work.
#[test]
fn a_refusal_names_its_cause_and_what_the_person_can_do() {
    let cursor = cursor();
    let chosen = unenforced_refusal(&request(READ), &cursor).unwrap();
    assert!(!chosen.held);
    let text = chosen.refusal(&cursor, &others(&["Claude Code", "Codex"]));
    assert_eq!(level_problem(&text), Some(LevelProblem::Refused), "{text}");
    assert!(
        text.ends_with("Run it with Full access, or switch it to Claude Code or Codex."),
        "{text}"
    );
    let text = chosen.refusal(&cursor, &[]);
    assert!(text.ends_with("Run it with Full access."), "{text}");

    let held = unenforced_refusal(&marked(READ), &cursor).unwrap();
    assert!(held.held);
    for names in [others(&[]), others(&["Codex"])] {
        let text = held.refusal(&cursor, &names);
        assert_eq!(level_problem(&text), None, "{text}");
        assert!(text.contains("held to Read only"), "{text}");
        assert_eq!(text.contains("Codex"), !names.is_empty(), "{text}");
        assert_eq!(
            text.contains("Start a new session"),
            names.is_empty(),
            "{text}"
        );
    }
}

/// DAN-120: a refusal suggests only agents that hold a level here, and
/// never the one already chosen.
#[test]
fn only_agents_that_hold_a_level_here_are_suggested() {
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(cursor()));
    registry.register(Arc::new(halterio_harness::mock::MockHarness {
        script: Vec::new(),
    }));
    assert_eq!(
        registry.holding_names(HarnessId::Cursor),
        Vec::<String>::new()
    );
    let shipped = crate::default_registry();
    let names = shipped.holding_names(HarnessId::Cursor);
    if cfg!(windows) {
        assert_eq!(names, Vec::<String>::new());
    } else {
        assert_eq!(names, ["Claude Code", "Codex"]);
        assert_eq!(shipped.holding_names(HarnessId::Codex), ["Claude Code"]);
        assert_eq!(shipped.holding_names(HarnessId::ClaudeCode), ["Codex"]);
    }
}

/// DAN-118: the fallback is opt-in, read from `ui-settings.json`.
#[test]
fn full_access_fallback_is_off_unless_settings_ask() {
    let dir = tempfile::tempdir().unwrap();
    assert!(!unheld_falls_back(None));
    assert!(!unheld_falls_back(Some(dir.path())), "no settings file");
    let path = dir.path().join("ui-settings.json");
    std::fs::write(&path, r#"{"unheldAccess":"ask"}"#).unwrap();
    assert!(!unheld_falls_back(Some(dir.path())));
    std::fs::write(&path, r#"{"unheldAccess":"fullAccess"}"#).unwrap();
    assert!(unheld_falls_back(Some(dir.path())));
}

/// Who may widen a run: Settings, the automation, a parent with Full
/// access. Never a held chat's run, one that must ask, or one whose agent
/// holds its level.
#[test]
fn only_a_choice_widens_a_run_and_never_a_held_one() {
    let cursor = cursor();
    let mock = halterio_harness::mock::MockHarness { script: Vec::new() };
    let full = |by| Some(Decision::FullAccess { asked: READ, by });

    let mut free = request(READ);
    let widened = widen(&mut free, &cursor, None, false, true).expect("Settings");
    assert_eq!(free.sandbox, FULL);
    assert_eq!(level_problem(&widened.notice), Some(LevelProblem::FellBack));
    assert!(
        widened.notice.contains("Settings → General"),
        "{}",
        widened.notice
    );

    for (by, says) in [
        (FullAccessBy::Automation, "on its automation"),
        (
            FullAccessBy::Parent,
            "The session that started it has Full access too",
        ),
    ] {
        let mut asked = request(READ);
        let widened = widen(&mut asked, &cursor, full(by), false, false).expect("chosen");
        assert_eq!(asked.sandbox, FULL);
        assert!(widened.notice.contains(says), "{}", widened.notice);
    }

    let refused = |mut request: RunRequest, harness: &dyn Harness, decision, marked, prefers| {
        let asked = request.sandbox;
        assert_eq!(
            widen(&mut request, harness, decision, marked, prefers),
            None
        );
        assert_eq!(request.sandbox, asked);
    };
    refused(request(READ), &cursor, None, false, false);
    refused(request(READ), &cursor, Some(Decision::Ask), false, true);
    // Held by a mark, or by the live automation run.
    refused(
        request(READ),
        &cursor,
        full(FullAccessBy::Automation),
        true,
        true,
    );
    refused(
        marked(READ),
        &cursor,
        full(FullAccessBy::Parent),
        false,
        true,
    );
    refused(marked(EDIT), &cursor, None, false, true);
    // Its agent holds it: nothing to choose.
    refused(
        request(READ),
        &mock,
        full(FullAccessBy::Parent),
        false,
        true,
    );
    // A plain Can edit chat was never held, so Settings say nothing of it.
    refused(request(EDIT), &cursor, None, false, true);
}

#[test]
fn a_decision_is_for_one_run() {
    let decisions = Decisions::default();
    let by = FullAccessBy::Automation;
    let first = Decision::FullAccess { asked: READ, by };
    decisions.record("chat", Some("m1"), first);
    assert_eq!(decisions.take("chat", "m2"), None, "another message's");
    assert_eq!(decisions.take("other", "m1"), None);
    assert_eq!(decisions.take("chat", "m1"), Some(first));
    assert_eq!(decisions.take("chat", "m1"), None, "used");
    // A new chat's first run, whatever its message.
    decisions.record("kid", None, first);
    assert_eq!(decisions.take("kid", "m9"), Some(first));
    assert_eq!(decisions.take("kid", "m10"), None);
}

#[test]
fn the_agent_is_told_what_was_asked_once() {
    let mut read = request(READ);
    let widened = widen(&mut read, &cursor(), None, false, true).unwrap();
    let mut prompt = "Look at the logs".to_string();
    widened.instruct(&mut prompt);
    assert!(
        prompt.starts_with("Look at the logs\n\n[Halterio:"),
        "{prompt}"
    );
    assert!(prompt.contains("Only read"), "{prompt}");
    let once = prompt.clone();
    widened.instruct(&mut prompt);
    assert_eq!(prompt, once, "a retried run's prompt has it");
    let mut command = "/compact".to_string();
    widened.instruct(&mut command);
    assert_eq!(command, "/compact");
}
