//! What a run ties to a pull request, for Halterio's pull request tools
//! (review F2-2): the event's pull request, whether it may post its one
//! review, and template prompts moved off `gh`.

use halterio_proto::automations::{PrEvent, PrTrigger};

use super::*;

/// A pull request event on #12 of `o/r`, run through its coalescing window.
async fn pr_run(rig: &Rig, pr_review: bool) -> AutomationRun {
    let mut a = automation(vec![Trigger::Pr(PrTrigger {
        events: vec![PrEvent::Opened],
        filters: Vec::new(),
        interval_minutes: None,
        coalesce_seconds: Some(1),
        command_prefix: None,
    })]);
    a.pr_review = pr_review;
    let a = rig.service.save(a, false).unwrap();
    let pr = triggers::PullRequest {
        number: 12,
        title: "Fix login".into(),
        url: "https://github.com/o/r/pull/12".into(),
        author: "octocat".into(),
        base: "main".into(),
        head: "fix/login".into(),
        head_sha: git(&rig.project, &["rev-parse", "HEAD"]),
        open: true,
        ..Default::default()
    };
    rig.service
        .on_trigger_event(triggers::TriggerEvent::Pr {
            repo: "o/r".into(),
            prs: vec![(
                pr,
                vec![triggers::PrHit {
                    event: PrEvent::Opened,
                    event_id: format!("pr:12:opened:{}", a.id),
                    actor: None,
                    actor_association: None,
                    text: None,
                    detail: "opened".into(),
                }],
            )],
            me: Some("octocat".into()),
        })
        .await;
    rig.tick_at(rig.clock.now() + TimeDelta::seconds(5)).await;
    let mut runs = rig.runs(&a.id);
    assert_eq!(runs.len(), 1);
    runs.remove(0)
}

#[tokio::test]
async fn a_review_automations_run_reaches_its_pull_request_and_posts_once() {
    let rig = Rig::new("2026-10-27T10:00:00Z");
    let run = pr_run(&rig, true).await;
    let chat = run.chat_id.clone().unwrap();
    let scope = rig.service.run_pull_request_scope(&chat).await.unwrap();
    assert_eq!(
        scope.pull_request.as_deref(),
        Some("https://github.com/o/r/pull/12")
    );
    assert_eq!(scope.repository.as_deref(), Some("o/r"));
    assert!(scope.may_review, "a live run of a review automation");
    assert_eq!(scope.run_id, run.id);

    rig.service.claim_review(&run.id).unwrap();
    let again = rig.service.claim_review(&run.id).unwrap_err().to_string();
    assert!(again.contains("already posted its review"), "{again}");
    // A refusal GitHub gave outright hands the claim back.
    rig.service.release_review(&run.id);
    rig.service.claim_review(&run.id).unwrap();
    // The count outlives the engine.
    let mut rig = rig;
    rig.restart();
    assert!(rig.service.claim_review(&run.id).is_err());
}

#[tokio::test]
async fn only_a_review_automation_on_a_pull_request_may_post() {
    let rig = Rig::new("2026-10-27T10:00:00Z");
    let run = pr_run(&rig, false).await;
    let scope = rig
        .service
        .run_pull_request_scope(run.chat_id.as_deref().unwrap())
        .await
        .unwrap();
    assert_eq!(
        scope.pull_request.as_deref(),
        Some("https://github.com/o/r/pull/12")
    );
    assert!(!scope.may_review, "not set to post reviews");

    // A manual run of a review automation has no pull request to post on.
    let mut manual = automation(vec![Trigger::Manual]);
    manual.pr_review = true;
    let manual = rig.service.save(manual, false).unwrap();
    let runs = rig
        .service
        .run_now(&manual.id, None, "Run now")
        .await
        .unwrap();
    let scope = rig
        .service
        .run_pull_request_scope(runs[0].chat_id.as_deref().unwrap())
        .await
        .unwrap();
    assert_eq!(scope.pull_request, None);
    assert!(!scope.may_review);
    // A chat no run started reaches nothing through automations.
    assert!(
        rig.service
            .run_pull_request_scope("someone-else")
            .await
            .is_none()
    );
}

#[tokio::test]
async fn an_agents_proposal_never_turns_on_reviews() {
    let rig = Rig::new("2026-10-27T10:00:00Z");
    let plain = rig
        .service
        .save(automation(vec![Trigger::Manual]), false)
        .unwrap();
    let mut asked = plain.clone();
    asked.pr_review = true;
    let change = rig
        .service
        .propose(Some(&plain.id), asked.clone(), Some("agent".into()), None)
        .unwrap();
    assert!(!change.proposed.pr_review);
    let change = rig
        .service
        .propose(None, asked, Some("agent".into()), None)
        .unwrap();
    assert!(!change.proposed.pr_review);
}

#[tokio::test]
async fn a_template_still_saying_gh_gets_its_new_prompt_at_start() {
    let mut rig = Rig::new("2026-10-27T10:00:00Z");
    let old = "Review pull request #{{pr.number}} ({{pr.title}}) against {{pr.base}}. Read the \
         diff with `gh pr diff {{pr.number}}` and leave review comments with `gh pr review`. \
         Don't change code. If the change looks good, report no_action.";
    let mut stale = automation(vec![Trigger::Manual]);
    stale.action.prompt = old.into();
    let stale = rig.service.save(stale, false).unwrap();
    let mut edited = automation(vec![Trigger::Manual]);
    edited.action.prompt = format!("{old} Mind the docs.");
    let edited = rig.service.save(edited, false).unwrap();
    rig.restart();
    let now = rig.service.inner.store.automation(&stale.id).unwrap();
    assert!(
        now.action.prompt.contains("`pull_request_diff`"),
        "{}",
        now.action.prompt
    );
    assert!(now.pr_review);
    let kept = rig.service.inner.store.automation(&edited.id).unwrap();
    assert!(
        kept.action.prompt.contains("gh pr diff"),
        "an edited prompt is the person's"
    );
    assert!(!kept.pr_review);
}
