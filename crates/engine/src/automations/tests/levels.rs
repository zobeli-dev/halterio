//! Levels no agent holds here (DAN-120): the fake host answers as Windows
//! does, where `enforces_sandbox` is false for every agent.

use halterio_proto::automations::{UnheldLevel, Watcher};
use halterio_proto::run_errors::FullAccessBy;

use super::*;

const WORKSPACE: SandboxLevel = SandboxLevel::WorkspaceWrite;
const FULL: SandboxLevel = SandboxLevel::DangerFullAccess;
const READ: SandboxLevel = SandboxLevel::ReadOnly;

fn windows(prefers_full_access: bool) -> LevelSupport {
    LevelSupport {
        agents: Vec::new(),
        prefers_full_access,
        windows: true,
    }
}

impl Rig {
    fn levels(&self, support: LevelSupport) {
        *lock(&self.host.levels) = support;
    }

    /// Automations saved on macOS, now on a computer where nothing holds.
    fn on_windows(now: &str, saved: &[Automation], prefers: bool) -> (Self, Vec<String>) {
        let rig = Rig::new(now);
        let ids = saved
            .iter()
            .map(|a| rig.service.save(a.clone(), false).unwrap().id)
            .collect();
        rig.levels(windows(prefers));
        rig.service.changed();
        (rig, ids)
    }

    fn chat(&self, id: &str, harness: HarnessId, sandbox: SandboxLevel, held: bool) {
        lock(&self.host.chats).insert(
            id.into(),
            ChatInfo {
                harness: Some(harness),
                sandbox: Some(sandbox),
                archived: false,
                cwd: None,
                branch: None,
                paused: false,
                bug: true,
                held,
            },
        );
    }

    fn unheld(&self, id: &str) -> Option<UnheldLevel> {
        self.service
            .snapshot()
            .automation(id)
            .unwrap()
            .unheld
            .clone()
    }

    fn choose(&self, id: &str) -> Result<Automation, EngineError> {
        let mut a = self.service.inner.store.automation(id).unwrap();
        a.action.allow_full_access = true;
        self.service.save(a, true)
    }
}

fn webhook() -> Trigger {
    Trigger::Webhook(Default::default())
}

fn message(chat: &str, triggers: Vec<Trigger>) -> Automation {
    let mut a = automation(triggers);
    a.action.kind = ActionKind::MessageChat;
    a.action.chat = Some(chat.into());
    a
}

/// Enforcement is the agent's own answer here: the same Claude Code and
/// Codex automations hold on macOS and need the person's choice on Windows.
#[test]
fn unattended_check_asks_the_agent_not_its_name() {
    let mac = LevelSupport {
        agents: vec![HarnessId::ClaudeCode, HarnessId::Codex],
        ..LevelSupport::default()
    };
    for harness in [HarnessId::ClaudeCode, HarnessId::Codex, HarnessId::Mock] {
        let mut a = automation(vec![daily("09:00")]);
        a.action.harness = harness;
        if harness != HarnessId::Mock {
            assert_eq!(unheld::unattended_check(&a, &mac, true), LevelPlan::AsSet);
        }
        let plan =
            |a: &Automation, prefers, own| unheld::unattended_check(a, &windows(prefers), own);
        let unheld = |runs| LevelPlan::Unheld {
            level: WORKSPACE,
            runs,
        };
        assert_eq!(
            plan(&a, false, true),
            unheld(UnheldRuns::NeedsChoice),
            "{harness:?}"
        );
        assert_eq!(
            plan(&a, true, true),
            unheld(UnheldRuns::Settings),
            "{harness:?}"
        );
        assert_eq!(
            plan(&a, true, false),
            unheld(UnheldRuns::NeedsChoice),
            "{harness:?}"
        );
        let mut on_event = a.clone();
        on_event.triggers.push(webhook());
        assert_eq!(plan(&on_event, true, true), unheld(UnheldRuns::NeedsChoice));
        on_event.action.allow_full_access = true;
        assert_eq!(plan(&on_event, false, true), unheld(UnheldRuns::Allowed));
        a.action.sandbox = Some(FULL);
        assert_eq!(plan(&a, false, true), LevelPlan::AsSet);
    }
}

/// A messaged session's own agent and level decide; no message says to use
/// an agent that can't hold a level here either.
#[test]
fn message_check_asks_the_sessions_agent() {
    let chat = |sandbox, held| ChatInfo {
        harness: Some(HarnessId::ClaudeCode),
        sandbox: Some(sandbox),
        archived: false,
        cwd: None,
        branch: None,
        paused: false,
        bug: false,
        held,
    };
    let check = |a: &Automation, chat: &ChatInfo, prefers| {
        unheld::message_check(a, chat, &windows(prefers), true)
    };
    let on_event = message("c", vec![webhook()]);
    let timer = message("c", vec![daily("09:00")]);
    for level in [READ, WORKSPACE, FULL] {
        assert_eq!(
            check(&on_event, &chat(level, false), true),
            Ok(LevelPlan::Unheld {
                level,
                runs: UnheldRuns::NeedsChoice
            }),
            "{level:?}: Settings don't answer for outside text"
        );
    }
    assert_eq!(
        check(&timer, &chat(WORKSPACE, false), false),
        Ok(LevelPlan::AsSet)
    );
    assert_eq!(
        check(&timer, &chat(FULL, false), false),
        Ok(LevelPlan::AsSet)
    );
    assert!(matches!(
        check(&timer, &chat(READ, false), false),
        Ok(LevelPlan::Unheld {
            runs: UnheldRuns::NeedsChoice,
            ..
        })
    ));
    // A session the host holds: no choice on the automation widens it.
    let mut chosen = on_event.clone();
    chosen.action.allow_full_access = true;
    let held = check(&chosen, &chat(WORKSPACE, true), true).unwrap_err();
    assert!(held.contains("held to Can edit"), "{held}");
    assert!(held.contains("doesn’t run on Windows"), "{held}");
    assert!(!held.contains("Codex"), "{held}");
}

#[tokio::test]
async fn saving_explains_the_level_and_takes_the_choice() {
    let rig = Rig::new("2026-12-23T10:00:00Z");
    rig.levels(windows(false));
    let mut a = automation(vec![daily("09:00")]);
    let err = rig.service.save(a.clone(), false).unwrap_err().to_string();
    assert_eq!(
        err.trim_start_matches("engine error: "),
        "Codex’s sandbox doesn’t run on Windows, so its runs can’t be held to Can edit. A run \
         would have full access to this computer. Choose “Run with Full access” to save it."
    );
    a.action.allow_full_access = true;
    let err = rig.service.save(a.clone(), false).unwrap_err().to_string();
    assert!(err.contains("second confirmation"), "{err}");
    let saved = rig.service.save(a, true).unwrap();
    assert_eq!(rig.unheld(&saved.id).unwrap().runs, UnheldRuns::Allowed);
    // Later edits keep it; outside text next to it asks again.
    let mut edited = saved.clone();
    edited.name = "Renamed".into();
    let mut edited = rig.service.save(edited, false).unwrap();
    edited.triggers.push(webhook());
    let err = rig
        .service
        .save(edited.clone(), false)
        .unwrap_err()
        .to_string();
    assert!(err.contains("second confirmation"), "{err}");
    let mut edited = rig.service.save(edited, true).unwrap();
    // Taking it back is saved, and waits.
    edited.action.allow_full_access = false;
    let taken_back = rig.service.save(edited, false).unwrap();
    assert!(rig.unheld(&taken_back.id).unwrap().needs_choice());
    let err = rig
        .service
        .run_now(&taken_back.id, None, "Run now")
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("Needs your choice"), "{err}");
}

/// The bug: a saved automation failed at every run and then paused. Now it
/// waits, says so once, and runs once the person chose.
#[tokio::test]
async fn an_automation_nothing_holds_waits_instead_of_failing() {
    let (rig, ids) = Rig::on_windows(
        "2026-12-23T08:00:00Z",
        &[automation(vec![daily("09:00")])],
        false,
    );
    let id = &ids[0];
    let due = at("2026-12-23T09:00:00Z") + offset_of(id) + TimeDelta::seconds(1);
    for day in 0..3 {
        rig.tick_at(due + TimeDelta::days(day)).await;
    }
    assert!(rig.host.started().is_empty());
    assert!(rig.runs(id).is_empty(), "nothing failed, nothing queued");
    let snapshot = rig.service.snapshot();
    let view = snapshot.automation(id).unwrap();
    assert!(view.unheld.as_ref().unwrap().needs_choice());
    assert_eq!(view.next_run_at, None);
    let error = view.error.as_deref().unwrap();
    assert!(error.starts_with("Needs your choice."), "{error}");
    assert_eq!(view.consecutive_failures, 0);
    let asked = |rig: &Rig| {
        rig.host
            .notices()
            .iter()
            .filter(|(_, body)| body.contains("Needs your choice"))
            .count()
    };
    assert_eq!(asked(&rig), 1, "{:?}", rig.host.notices());
    let err = rig
        .service
        .run_now(id, None, "Run now")
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("Run with Full access"), "{err}");

    rig.choose(id).unwrap();
    rig.service.tick(rig.clock.now()).await;
    assert!(rig.host.started().is_empty(), "the missed times don't run");
    let run = rig
        .service
        .run_now(id, None, "Run now")
        .await
        .unwrap()
        .remove(0);
    let chat = run.chat_id.unwrap();
    let recorded = lock(&rig.host.recorded);
    assert_eq!(
        recorded.unheld,
        [(
            chat.clone(),
            Some(Decision::FullAccess {
                asked: WORKSPACE,
                by: FullAccessBy::Automation
            })
        )]
    );
    assert!(
        recorded.held.is_empty(),
        "no mark the run would be refused for"
    );
    drop(recorded);
    assert!(!enforced_chat(&chat));
    assert_eq!(rig.host.chat(&chat).unwrap().sandbox, Some(FULL));
    assert_eq!(asked(&rig), 1);
}

/// A run that was already paused by its failures comes back with the choice.
#[tokio::test]
async fn the_choice_clears_the_failures_it_had() {
    let (rig, ids) = Rig::on_windows(
        "2026-12-23T08:00:00Z",
        &[automation(vec![daily("09:00")])],
        false,
    );
    rig.service
        .inner
        .store
        .update_state(&ids[0], |s| {
            s.consecutive_failures = 5;
            s.paused_error = Some("Paused after 5 failures in a row.".into());
        })
        .unwrap();
    rig.choose(&ids[0]).unwrap();
    let snapshot = rig.service.snapshot();
    let view = snapshot.automation(&ids[0]).unwrap();
    assert_eq!(view.error, None);
    assert_eq!(view.consecutive_failures, 0);
    assert!(view.next_run_at.is_some());
}

/// `hold_chat` and Settings: where the agent holds its level the chat stays
/// held whatever Settings say; where nothing holds, Settings answer only for
/// the schedules the person wrote.
#[tokio::test]
async fn settings_run_the_persons_schedules_and_never_unhold_a_held_chat() {
    let rig = Rig::new("2026-12-23T08:00:00Z");
    lock(&rig.host.levels).prefers_full_access = true;
    let held = rig
        .service
        .save(automation(vec![daily("09:00")]), false)
        .unwrap();
    let run = rig
        .service
        .run_now(&held.id, None, "Run now")
        .await
        .unwrap()
        .remove(0);
    let chat = run.chat_id.unwrap();
    assert_eq!(lock(&rig.host.recorded).held, [(chat.clone(), WORKSPACE)]);
    assert_eq!(lock(&rig.host.recorded).unheld, [(chat.clone(), None)]);
    assert!(enforced_chat(&chat));

    let mut on_event = automation(vec![daily("09:00"), webhook()]);
    on_event.name = "On event".into();
    let (rig, ids) = Rig::on_windows(
        "2026-12-23T08:00:00Z",
        &[automation(vec![daily("09:00")]), on_event],
        true,
    );
    let run = rig
        .service
        .run_now(&ids[0], None, "Run now")
        .await
        .unwrap()
        .remove(0);
    assert!(matches!(
        lock(&rig.host.recorded).unheld[0].1,
        Some(Decision::FullAccess {
            by: FullAccessBy::Settings,
            ..
        })
    ));
    assert!(!enforced_chat(&run.chat_id.unwrap()));
    // The other one may fire on outside text: its schedule waits too.
    assert!(rig.unheld(&ids[1]).unwrap().needs_choice());
    let due = at("2026-12-23T09:00:00Z") + offset_of(&ids[1]) + TimeDelta::seconds(1);
    rig.tick_at(due).await;
    assert!(rig.runs(&ids[1]).is_empty());
}

/// Outside text never runs wider than its session or automation without
/// "Run with Full access" on that automation, Settings or not.
#[tokio::test]
async fn outside_text_waits_for_this_automations_choice() {
    for (chat, level) in [("ro", READ), ("edit", WORKSPACE), ("full", FULL)] {
        let rig = Rig::new("2026-12-23T08:00:00Z");
        rig.chat(chat, HarnessId::ClaudeCode, level, false);
        rig.levels(windows(true));
        let mut a = message(chat, vec![webhook()]);
        a.name = format!("Tell {chat}");
        let err = rig.service.save(a.clone(), false).unwrap_err().to_string();
        assert!(err.contains("could steer the agent"), "{err}");
        assert!(
            !err.contains("Codex") && !err.contains("message a session"),
            "{err}"
        );
        a.action.allow_full_access = true;
        let saved = rig.service.save(a, true).unwrap();
        rig.service
            .run_now(&saved.id, None, "Run now")
            .await
            .unwrap();
        let recorded = lock(&rig.host.recorded);
        let expected = (level != FULL).then_some(Decision::FullAccess {
            asked: level,
            by: FullAccessBy::Automation,
        });
        assert_eq!(recorded.unheld.last(), Some(&(chat.to_string(), expected)));
        assert_eq!(
            recorded.may_steer.last(),
            Some(&false),
            "never into a live turn"
        );
        drop(recorded);
        assert!(!enforced_chat(chat));
    }
}

/// A session changed agents after the save: the queued event skips, and the
/// automation asks, instead of pausing with an error.
#[tokio::test]
async fn a_level_lost_after_the_save_skips_what_is_queued() {
    let rig = Rig::new("2026-12-23T08:00:00Z");
    rig.chat("c", HarnessId::ClaudeCode, WORKSPACE, false);
    let a = rig
        .service
        .save(message("c", vec![webhook()]), false)
        .unwrap();
    let mut fire = Fire::manual("", rig.clock.now());
    fire.manual = false;
    fire.trigger.kind = TriggerKind::Webhook;
    rig.service.fire(&a, fire).await.unwrap();
    rig.levels(windows(true));
    rig.service.dispatch().await;
    assert!(lock(&rig.host.recorded).sent.is_empty());
    let run = rig.runs(&a.id).remove(0);
    assert_eq!(run.status, RunStatus::Skipped);
    assert_eq!(
        run.skip_reason.unwrap().describe(),
        "preflight: it needs your choice to run with Full access"
    );
}

/// The messaged session moves to an agent that holds its level again: the
/// automation reacts to its trigger again, with nothing saved in between.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_level_that_holds_again_watches_again() {
    let rig = Rig::new("2026-12-23T08:00:00Z");
    rig.chat("c", HarnessId::ClaudeCode, WORKSPACE, false);
    let inbox = rig._dir.path().join("drop");
    std::fs::create_dir_all(&inbox).unwrap();
    let trigger = Trigger::Folder(halterio_proto::automations::FolderTrigger {
        path: inbox.to_string_lossy().to_string(),
        pattern: None,
        recursive: false,
    });
    rig.service
        .save(message("c", vec![trigger]), false)
        .unwrap();
    let held = lock(&rig.host.levels).clone();
    rig.levels(windows(false));
    rig.service.start();
    let state_dir = rig.service.state_dir();
    let watched = || {
        std::fs::read_dir(&state_dir).is_ok_and(|entries| {
            entries
                .flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with("folder-"))
        })
    };
    let until = async |done: &(dyn Fn() -> bool + Sync)| {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while !done() && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        done()
    };
    assert!(until(&|| !rig.host.notices().is_empty()).await, "it asks");
    assert!(!watched(), "nothing is watched while it waits");
    rig.levels(held);
    rig.service.poke();
    assert!(until(&watched).await, "it watches again");
    rig.service.stop();
}

/// A watcher's outside text runs at the session's level: it carries word
/// that Settings aren't to widen it. A timer's doesn't.
#[tokio::test]
async fn a_watchers_outside_text_is_never_widened_by_settings() {
    let rig = Rig::new("2026-12-23T08:00:00Z");
    rig.chat("c", HarnessId::ClaudeCode, READ, false);
    rig.levels(windows(true));
    for (trigger, expected) in [(webhook(), Some(Decision::Ask)), (daily("09:00"), None)] {
        let mut a = message("c", vec![trigger]);
        a.watcher = Some(Watcher {
            on: "CI".into(),
            link: None,
            expires_at: at("2026-12-24T08:00:00Z"),
        });
        let saved = rig.service.save(a, false).unwrap();
        rig.service
            .run_now(&saved.id, None, "Run now")
            .await
            .unwrap();
        assert_eq!(
            lock(&rig.host.recorded).unheld.last(),
            Some(&("c".to_string(), expected))
        );
    }
}

/// An agent can't give an automation the choice, nor carry the person's to
/// outside text; approving its proposal leaves the choice to them.
#[tokio::test]
async fn an_agents_proposal_never_brings_the_choice() {
    let rig = Rig::new("2026-12-23T08:00:00Z");
    rig.levels(windows(true));
    let mut wants = automation(vec![daily("09:00")]);
    wants.action.allow_full_access = true;
    let change = rig
        .service
        .propose(None, wants, Some("chat".into()), None)
        .unwrap();
    assert!(!change.proposed.action.allow_full_access);
    let card = rig.service.snapshot().pending[0].clone();
    assert!(
        card.unheld.unwrap().needs_choice(),
        "the card says what follows"
    );
    let saved = rig.service.resolve(&change.id, true).unwrap().unwrap();
    // Settings answer for what the person wrote, not for this.
    assert!(rig.unheld(&saved.id).unwrap().needs_choice());
    let chosen = rig.choose(&saved.id).unwrap();

    let mut prompt = chosen.clone();
    prompt.action.prompt = "Something else".into();
    let change = rig
        .service
        .propose(Some(&chosen.id), prompt, None, None)
        .unwrap();
    assert!(change.proposed.action.allow_full_access, "kept as it was");
    let mut event = chosen.clone();
    event.triggers.push(webhook());
    let change = rig
        .service
        .propose(Some(&chosen.id), event, None, None)
        .unwrap();
    assert!(!change.proposed.action.allow_full_access);
    rig.service.resolve(&change.id, true).unwrap();
    assert!(rig.unheld(&chosen.id).unwrap().needs_choice());
    // The person's own save makes it theirs: Settings answer for a schedule.
    let mut own = rig.service.inner.store.automation(&chosen.id).unwrap();
    own.triggers.truncate(1);
    rig.service.save(own, false).unwrap();
    assert_eq!(rig.unheld(&chosen.id).unwrap().runs, UnheldRuns::Settings);
}

/// After an engine restart a widened run isn't held again (which would
/// refuse its next turn), and a held one is.
#[tokio::test]
async fn a_restart_keeps_each_live_run_as_it_was() {
    let mut rig = Rig::new("2026-12-23T08:00:00Z");
    let a = rig
        .service
        .save(automation(vec![Trigger::Manual]), false)
        .unwrap();
    let held = rig
        .service
        .run_now(&a.id, None, "Run now")
        .await
        .unwrap()
        .remove(0);
    let held = held.chat_id.unwrap();
    rig.levels(windows(false));
    let mut b = automation(vec![Trigger::Manual]);
    b.action.allow_full_access = true;
    let b = rig.service.save(b, true).unwrap();
    let wide = rig
        .service
        .run_now(&b.id, None, "Run now")
        .await
        .unwrap()
        .remove(0);
    let wide = wide.chat_id.unwrap();
    for chat in [&held, &wide] {
        lock(&HELD_LIVE).remove(chat);
    }
    rig.restart();
    assert!(enforced_chat(&held));
    assert!(!enforced_chat(&wide));
}

/// State and definitions from before the choice load, and say what they need.
#[tokio::test]
async fn a_store_from_before_the_choice_loads() {
    let mut rig = Rig::new("2026-12-23T08:00:00Z");
    let id = rig
        .service
        .save(automation(vec![daily("09:00")]), false)
        .unwrap()
        .id;
    let file = rig.root.join("automations.json");
    let text = std::fs::read_to_string(&file).unwrap();
    for field in ["allowFullAccess", "agentWritten", "choiceAsked", "unheld"] {
        assert!(
            !text.contains(field),
            "{field} is written only when it says something"
        );
    }
    rig.levels(windows(false));
    rig.restart();
    assert!(rig.unheld(&id).unwrap().needs_choice());
}
