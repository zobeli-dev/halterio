//! A bug's other conversations in a real engine (H13,
//! `halterio_engine::hive_threads`): a session made one with
//! `Mutate setHiveThread` leads from the bug's home (the bug's guide, one
//! more line, the bug's id on its Halterio server, a digest of its own);
//! the two conversations' needs are merged into the bug's row with who
//! listed each, whichever of them writes; a crew session the conversation
//! starts reports to the conversation and its report is kept in the bug's
//! home; and deleting the conversation for good takes its digest.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use serde_json::json;

use halterio_doc::{MessagePart, MessageRole};
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_proto::{
    AgentEvent, ChatConfig, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest,
    SandboxLevel, SteeringMode,
};
use halterio_rpc::methods;

const REPORT: &str = "[Report from a Halterio side chat you started";

/// Records every run and answers it at once.
struct Capture(Arc<Mutex<Vec<RunRequest>>>);

#[async_trait]
impl Harness for Capture {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Capture"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        _: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        self.0.lock().unwrap().push(request);
        Ok(futures::stream::iter(vec![
            Ok(AgentEvent::TextDelta {
                text: "Done with it.".into(),
            }),
            Ok(AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: Some("provider-session".into()),
            }),
        ])
        .boxed())
    }
}

fn run(prompt: &str, cwd: &str) -> RunRequest {
    RunRequest {
        account: None,
        mcp: None,
        prompt: prompt.into(),
        harness: Some(HarnessId::Mock),
        model: None,
        reasoning: None,
        model_options: Default::default(),
        cwd: cwd.into(),
        sandbox: SandboxLevel::WorkspaceWrite,
        auto_approve: true,
        resume: None,
        attachments: vec![],
        worktree: None,
        env: Default::default(),
    }
}

async fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(tokio::time::Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn typed(core: &EngineCore, chat: &str) -> Vec<String> {
    core.doc_host
        .open(chat)
        .unwrap()
        .doc()
        .read_entries()
        .unwrap()
        .iter()
        .filter(|entry| entry.role == MessageRole::User)
        .flat_map(|entry| entry.parts.iter())
        .filter_map(|part| match part {
            MessagePart::Text { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_bug_s_other_conversation_leads_from_its_home() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let requests = Arc::new(Mutex::new(Vec::new()));
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(Capture(requests.clone())));
    let core = EngineCore::assemble(&data, Arc::new(registry), HarnessId::Mock, None)
        .expect("engine core assembles");
    core.sessions.set_ipc_port(27697);
    core.sessions
        .set_ipc_token_file(data.join("ipc-token-agent"));
    let client = halterio_rpc::memory_client(core.rpc_service());
    let mutate = |params: serde_json::Value| client.call(methods::MUTATE, params);

    let cwd = dir.path().join("web");
    std::fs::create_dir_all(&cwd).unwrap();
    let cwd = cwd.to_string_lossy().into_owned();
    let space = uuid::Uuid::new_v4().to_string();
    mutate(json!({"op": "createSpace", "spaceId": space, "deviceId": core.device_id, "path": cwd}))
        .await
        .unwrap();
    let config = json!({"harness": "mock", "model": "mock-1", "reasoning": null,
        "sandbox": "workspace-write"});
    let [bug, thread, plain] =
        std::array::from_fn::<String, 3, _>(|_| uuid::Uuid::new_v4().to_string());
    for (chat, title) in [(&bug, "Checkout"), (&thread, "Morning check"), (&plain, "Plain")] {
        mutate(json!({"op": "createChat", "chatId": chat, "spaceId": space, "config": config}))
            .await
            .unwrap();
        mutate(json!({"op": "renameChat", "chatId": chat, "title": title}))
            .await
            .unwrap();
    }
    mutate(json!({"op": "setHiveBug", "chatId": bug, "species": "ant"}))
        .await
        .unwrap();

    // What "New conversation" sends after making the session.
    let refused = mutate(json!({"op": "setHiveThread", "chatId": thread, "bugChatId": plain}))
        .await
        .unwrap_err();
    assert!(format!("{refused:?}").contains("That bug isn’t in the Hive."), "{refused:?}");
    mutate(json!({"op": "setHiveThread", "chatId": thread, "bugChatId": bug}))
        .await
        .unwrap();
    let published = core.workspace.watch_sidebar_preferences();
    wait_until("the conversation wasn't published", || {
        published.borrow().hive_threads.len() == 1
    })
    .await;
    {
        let row = published.borrow().hive_threads[0].clone();
        assert_eq!((row.session_id.as_str(), row.bug_id.as_str()), (thread.as_str(), bug.as_str()));
        assert_eq!(published.borrow().hive.len(), 1, "not a bug of its own");
    }
    assert!(
        mutate(json!({"op": "setHiveBug", "chatId": thread, "species": "moth"}))
            .await
            .is_err(),
        "a conversation can't be a bug"
    );

    let dispatch = |chat: String, prompt: &'static str, id: &'static str| {
        let (core, cwd) = (&core, cwd.clone());
        async move {
            core.sessions
                .dispatch(&chat, HarnessId::Mock, run(prompt, &cwd), Some(id.into()))
                .await
                .unwrap();
        }
    };
    let wait_for = |count: usize| {
        let requests = requests.clone();
        async move {
            tokio::time::timeout(Duration::from_secs(10), async {
                while requests.lock().unwrap().len() < count {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("the run started");
        }
    };

    dispatch(bug.clone(), "Plan the release.", "u1").await;
    wait_for(1).await;
    let home = data.join("hive").join(&bug);
    let home_text = home.to_string_lossy().into_owned();
    {
        let first = requests.lock().unwrap()[0].clone();
        assert!(!first.prompt.contains("one of Checkout’s conversations"), "{}", first.prompt);
        let env = first.mcp.unwrap().env;
        assert_eq!(env["HALTERIO_HIVE_BUG"], bug, "the bug's own server names itself");
    }

    // The conversation's run: the bug's line, then its own; the bug's home
    // and id on its Halterio server; a digest of its own.
    tokio::time::sleep(Duration::from_millis(200)).await;
    dispatch(thread.clone(), "Check the night's builds.", "u2").await;
    wait_for(2).await;
    let request = requests.lock().unwrap()[1].clone();
    assert!(
        request.prompt.starts_with(
            "Check the night's builds.\n\n[Halterio: you are Checkout, a lead in the Hive."
        ),
        "{}",
        request.prompt
    );
    assert!(request.prompt.contains(&format!("{home_text}/LEAD.md")));
    assert!(
        request.prompt.ends_with(
            "\n\n[Halterio: this is one of Checkout’s conversations, “Morning check”, not its home. \
Rules, crew rules and notes are shared with its other conversations: add lines, don’t replace \
them. Your digest here is this conversation’s own (`digest`). Crew you start here report to \
this conversation. Nobody typed this line.]"
        ),
        "{}",
        request.prompt
    );
    let env = request.mcp.expect("the run carries the halterio MCP server").env;
    assert_eq!(env["HALTERIO_HIVE_HOME"], home_text);
    assert_eq!(env["HALTERIO_HIVE_BUG"], bug);
    let own_digest = home.join("threads").join(format!("{thread}.md"));
    assert!(
        std::fs::read_to_string(&own_digest)
            .unwrap()
            .starts_with("# Checkout, Morning check: digest"),
    );
    assert!(!data.join("hive").join(&thread).exists(), "no home of its own");
    let guide = std::fs::read_to_string(home.join("LEAD.md")).unwrap();
    assert!(guide.starts_with("# How Checkout leads"), "the bug's guide");
    assert!(guide.contains("## More than one conversation"), "{guide}");
    assert!(guide.contains("“Morning check”"), "{guide}");
    assert_eq!(typed(&core, &thread), ["Check the night's builds."]);

    // Two leads, one row: each publishes its own lines, the host merges
    // them, the home's first, with who listed each.
    std::fs::write(
        home.join("DIGEST.md"),
        "# Checkout: digest\n\n## Needs you\n- Pick Stripe or Adyen.\n\n## New\n",
    )
    .unwrap();
    std::fs::write(&own_digest, "## Needs you\n- Approve the 0.9 notes.\n").unwrap();
    mutate(json!({"op": "setHiveNeeds", "chatId": thread, "needs": ["Approve the 0.9 notes."]}))
        .await
        .unwrap();
    wait_until("the merged needs weren't published", || {
        published
            .borrow()
            .hive_needs
            .first()
            .is_some_and(|needs| needs.items.len() == 2)
    })
    .await;
    let needs = published.borrow().hive_needs[0].clone();
    assert_eq!(needs.session_id, bug, "on the bug's row");
    assert_eq!(needs.items, ["Pick Stripe or Adyen.", "Approve the 0.9 notes."]);
    assert_eq!(needs.from, [bug.clone(), thread.clone()]);
    // The home answers its own: the conversation's line stays.
    mutate(json!({"op": "setHiveNeeds", "chatId": bug, "needs": []}))
        .await
        .unwrap();
    wait_until("the home's answer wasn't published", || {
        published.borrow().hive_needs[0].items.len() == 1
    })
    .await;
    let needs = published.borrow().hive_needs[0].clone();
    assert_eq!(needs.items, ["Approve the 0.9 notes."]);
    assert_eq!(halterio_proto::hive::need_from(&needs, 0), thread);

    // A crew session the conversation starts: the bug's rules reach it, its
    // report wakes the conversation and is kept in the bug's home.
    std::fs::write(home.join("CREW.md"), "# Crew\n- Drafts only.\n").unwrap();
    let crew = uuid::Uuid::new_v4().to_string();
    core.workspace
        .create_chat_with_parent(
            &crew,
            Some(&space),
            None,
            Some(serde_json::from_value::<ChatConfig>(config.clone()).unwrap()),
            None,
            Some(thread.clone()),
        )
        .unwrap();
    core.workspace.rename_chat(&crew, "Changelog draft").unwrap();
    core.doc_host
        .queue_command_with_transfers(
            &crew,
            halterio_doc::SessionCommandPayload::Run {
                request: run("Draft the changelog.", &cwd),
                message_id: uuid::Uuid::new_v4().to_string(),
            },
            Vec::new(),
            Some(halterio_proto::mesh::AgentOrigin {
                device_id: core.device_id.clone(),
                chat_id: Some(thread.clone()),
            }),
        )
        .unwrap();
    wait_until("the crew session's report didn't reach the conversation", || {
        typed(&core, &thread).iter().any(|text| text.starts_with(REPORT))
    })
    .await;
    let brief = requests
        .lock()
        .unwrap()
        .iter()
        .find(|request| request.prompt.starts_with("Draft the changelog."))
        .cloned()
        .expect("the crew session ran");
    assert!(
        brief.prompt.contains("you work in Checkout’s crew in the Hive")
            && brief.prompt.contains("- Drafts only."),
        "{}",
        brief.prompt
    );
    assert!(
        !typed(&core, &bug).iter().any(|text| text.starts_with(REPORT)),
        "the report wakes the conversation that asked, not the home"
    );
    wait_until("the report wasn't kept in the bug's home", || {
        std::fs::read_dir(home.join("reports"))
            .map(|entries| entries.count() == 1)
            .unwrap_or(false)
    })
    .await;
    // The guide's crew is the bug's and its conversations'.
    let _: halterio_proto::hive::HomeFiles = client
        .call_as(methods::HIVE_FILES, json!({ "chatId": bug }))
        .await
        .unwrap();
    let guide = std::fs::read_to_string(home.join("LEAD.md")).unwrap();
    assert!(
        guide.contains("| Changelog draft · in “Morning check” |"),
        "{guide}"
    );

    // The bug paused: what a conversation's crew reports waits with it, and
    // goes to the bug's own session in its one resume message (H11).
    mutate(json!({"op": "setHivePaused", "chatId": bug, "paused": true}))
        .await
        .unwrap();
    let second = uuid::Uuid::new_v4().to_string();
    core.workspace
        .create_chat_with_parent(
            &second,
            Some(&space),
            None,
            Some(serde_json::from_value::<ChatConfig>(config.clone()).unwrap()),
            None,
            Some(thread.clone()),
        )
        .unwrap();
    core.workspace.rename_chat(&second, "Tax check").unwrap();
    core.doc_host
        .queue_command_with_transfers(
            &second,
            halterio_doc::SessionCommandPayload::Run {
                request: run("Check the tax rounding.", &cwd),
                message_id: uuid::Uuid::new_v4().to_string(),
            },
            Vec::new(),
            Some(halterio_proto::mesh::AgentOrigin {
                device_id: core.device_id.clone(),
                chat_id: Some(thread.clone()),
            }),
        )
        .unwrap();
    wait_until("the paused bug's row didn't count what waits", || {
        published.borrow().hive.first().is_some_and(|bug| bug.held == 1)
    })
    .await;
    let reports_to = |chat: &str| {
        typed(&core, chat)
            .iter()
            .filter(|text| text.starts_with(REPORT))
            .count()
    };
    assert_eq!(reports_to(&thread), 1, "held, not sent to the conversation");
    mutate(json!({"op": "setHivePaused", "chatId": bug, "paused": false}))
        .await
        .unwrap();
    wait_until("the resume message didn't reach the bug", || {
        typed(&core, &bug)
            .iter()
            .any(|text| text.starts_with("[Held for you while the person paused you") && text.contains("Tax check"))
    })
    .await;
    assert_eq!(reports_to(&thread), 1);

    // Deleted for good: its digest goes; the home stays.
    mutate(json!({"op": "deleteChat", "chatId": thread}))
        .await
        .unwrap();
    wait_until("the deleted conversation's digest stayed", || !own_digest.exists()).await;
    assert!(home.join("RULES.md").is_file());
    // Its "Needs you" line left the bug's row with it, without a run.
    wait_until("the deleted conversation's line stayed on the bug's row", || {
        published.borrow().hive_needs.first().is_some_and(|needs| {
            !needs.items.iter().any(|item| item == "Approve the 0.9 notes.")
        })
    })
    .await;
    let needs = published.borrow().hive_needs[0].clone();
    assert!(
        !needs.items.iter().any(|item| item == "Approve the 0.9 notes."),
        "{needs:?}"
    );
    assert!(needs.from.iter().all(|from| from == &bug), "{needs:?}");
    core.shutdown().await;
}

/// H13: a bug's crew is its conversations' crews together, so the end of a
/// turn any lead of the bug started in a crew session of that bug is
/// reported to the lead that started it (the one that asked gets the
/// answer), whichever lead is the session's parent; the report is kept in
/// the bug's home. A lead of another bug driving it is reported to nobody.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_lead_that_asked_another_conversations_crew_hears_the_answer() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let requests = Arc::new(Mutex::new(Vec::new()));
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(Capture(requests.clone())));
    let core = EngineCore::assemble(&data, Arc::new(registry), HarnessId::Mock, None)
        .expect("engine core assembles");
    core.sessions.set_ipc_port(27698);
    core.sessions
        .set_ipc_token_file(data.join("ipc-token-agent"));
    let client = halterio_rpc::memory_client(core.rpc_service());
    let mutate = |params: serde_json::Value| client.call(methods::MUTATE, params);

    let cwd = dir.path().join("web");
    std::fs::create_dir_all(&cwd).unwrap();
    let cwd = cwd.to_string_lossy().into_owned();
    let space = uuid::Uuid::new_v4().to_string();
    mutate(json!({"op": "createSpace", "spaceId": space, "deviceId": core.device_id, "path": cwd}))
        .await
        .unwrap();
    let config = json!({"harness": "mock", "model": "mock-1", "reasoning": null,
        "sandbox": "workspace-write"});
    let [bug, thread, other] =
        std::array::from_fn::<String, 3, _>(|_| uuid::Uuid::new_v4().to_string());
    for (chat, title) in [(&bug, "Checkout"), (&thread, "Morning check"), (&other, "Billing")] {
        mutate(json!({"op": "createChat", "chatId": chat, "spaceId": space, "config": config}))
            .await
            .unwrap();
        mutate(json!({"op": "renameChat", "chatId": chat, "title": title}))
            .await
            .unwrap();
    }
    mutate(json!({"op": "setHiveBug", "chatId": bug, "species": "ant"}))
        .await
        .unwrap();
    mutate(json!({"op": "setHiveBug", "chatId": other, "species": "bee"}))
        .await
        .unwrap();
    mutate(json!({"op": "setHiveThread", "chatId": thread, "bugChatId": bug}))
        .await
        .unwrap();
    let published = core.workspace.watch_sidebar_preferences();
    wait_until("the conversation wasn't published", || {
        published.borrow().hive_threads.len() == 1
    })
    .await;

    // A crew session of `parent`, its first turn sent by `by`.
    let crew = |parent: &str, title: &str, by: &str, prompt: &'static str| {
        let id = uuid::Uuid::new_v4().to_string();
        core.workspace
            .create_chat_with_parent(
                &id,
                Some(&space),
                None,
                Some(serde_json::from_value::<ChatConfig>(config.clone()).unwrap()),
                None,
                Some(parent.to_owned()),
            )
            .unwrap();
        core.workspace.rename_chat(&id, title).unwrap();
        core.doc_host
            .queue_command_with_transfers(
                &id,
                halterio_doc::SessionCommandPayload::Run {
                    request: run(prompt, &cwd),
                    message_id: uuid::Uuid::new_v4().to_string(),
                },
                Vec::new(),
                Some(halterio_proto::mesh::AgentOrigin {
                    device_id: core.device_id.clone(),
                    chat_id: Some(by.to_owned()),
                }),
            )
            .unwrap();
        id
    };
    let reports_to = |chat: &str, title: &str| {
        typed(&core, chat)
            .iter()
            .filter(|text| text.starts_with(REPORT) && text.contains(title))
            .count()
    };
    let ran = |prompt: &'static str| {
        let requests = requests.clone();
        move || requests.lock().unwrap().iter().any(|r| r.prompt.starts_with(prompt))
    };

    // The person's first message makes the bug's home.
    core.sessions
        .dispatch(&bug, HarnessId::Mock, run("Plan the release.", &cwd), Some("u1".into()))
        .await
        .unwrap();
    wait_until("the bug's first turn didn't run", ran("Plan the release.")).await;
    wait_until("the bug's home wasn't made", || {
        data.join("hive").join(&bug).join("LEAD.md").is_file()
    })
    .await;

    // The conversation's crew, asked by the bug's own session (the resumed
    // bug answering a held report): the bug hears it.
    crew(&thread, "Release cut", &bug, "Cut the release.");
    wait_until("the report didn't reach the bug that asked", || {
        reports_to(&bug, "Release cut") == 1
    })
    .await;
    assert_eq!(reports_to(&thread, "Release cut"), 0, "not the parent: it didn't ask");

    // The bug's own crew, asked by the conversation: the conversation hears it.
    crew(&bug, "Tax check", &thread, "Check the tax rounding.");
    wait_until("the report didn't reach the conversation that asked", || {
        reports_to(&thread, "Tax check") == 1
    })
    .await;
    assert_eq!(reports_to(&bug, "Tax check"), 0);
    wait_until("the reports weren't kept in the bug's home", || {
        std::fs::read_dir(data.join("hive").join(&bug).join("reports"))
            .map(|entries| entries.count() == 2)
            .unwrap_or(false)
    })
    .await;

    // A lead of another bug: nobody is woken.
    crew(&bug, "Stray ask", &other, "Look at billing.");
    wait_until("the stray turn didn't run", ran("Look at billing.")).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    for lead in [&bug, &thread, &other] {
        assert_eq!(reports_to(lead, "Stray ask"), 0, "a lead of another bug isn't told");
    }

    // Paused: what the conversation asked of the bug's crew waits with the
    // bug, as a parent's would (H11).
    mutate(json!({"op": "setHivePaused", "chatId": bug, "paused": true}))
        .await
        .unwrap();
    crew(&bug, "Coupon check", &thread, "Check the coupons.");
    wait_until("the paused bug's row didn't count what waits", || {
        published.borrow().hive.iter().any(|row| row.session_id == bug && row.held == 1)
    })
    .await;
    assert_eq!(reports_to(&thread, "Coupon check"), 0, "held, not sent");
    core.shutdown().await;
}
