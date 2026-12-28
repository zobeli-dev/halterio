//! The Hive in a real engine (docs/design/hive.md): what the bug dialog
//! sends (an empty session, its name, its place in the Hive) lands as one bug
//! in the published sidebar preferences; editing keeps the day it joined; and
//! leaving takes it out without touching the session. The row rules are
//! tested in `halterio_doc::registry::hive`.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_proto::HarnessId;
use halterio_proto::hive::Species;
use halterio_rpc::methods;

async fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(tokio::time::Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_bug_is_an_empty_named_session_in_the_hive() {
    let dir = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble(
        &dir.path().join("data"),
        Arc::new(HarnessRegistry::new()),
        HarnessId::Mock,
        None,
    )
    .expect("engine core assembles");
    let client = halterio_rpc::memory_client(core.rpc_service());
    let mutate = |params: serde_json::Value| client.call(methods::MUTATE, params);

    let mut spaces = Vec::new();
    for name in ["web", "api"] {
        let cwd = dir.path().join(name);
        std::fs::create_dir_all(&cwd).unwrap();
        let space = uuid::Uuid::new_v4().to_string();
        mutate(
            json!({"op": "createSpace", "spaceId": space, "deviceId": core.device_id,
            "path": cwd.to_string_lossy()}),
        )
        .await
        .unwrap();
        spaces.push(space);
    }
    let (web, api) = (spaces[0].clone(), spaces[1].clone());

    // What the dialog sends: no agent and no first message.
    let chat = uuid::Uuid::new_v4().to_string();
    mutate(json!({"op": "createChat", "chatId": chat, "spaceId": web}))
        .await
        .unwrap();
    mutate(
        json!({"op": "renameChat", "chatId": chat, "title": "Checkout",
        "targetDeviceId": core.device_id}),
    )
    .await
    .unwrap();
    mutate(
        json!({"op": "setHiveBug", "chatId": chat, "species": "beetle",
        "spaceIds": [api, web], "githubRepos": ["acme/site", "ACME/Site", "not a repo"]}),
    )
    .await
    .unwrap();

    let row = core
        .workspace
        .chat(&chat)
        .unwrap()
        .expect("the session exists");
    assert_eq!(row.title.as_deref(), Some("Checkout"));
    assert_eq!(row.space_id.as_deref(), Some(web.as_str()));
    assert!(row.config.is_none() && row.parent_chat_id.is_none());

    let published = core.workspace.watch_sidebar_preferences();
    wait_until("the bug wasn't published", || {
        published.borrow().hive.len() == 1
    })
    .await;
    let bug = published.borrow().hive[0].clone();
    assert_eq!(bug.session_id, chat);
    assert_eq!(bug.species, Species::Beetle);
    assert_eq!(
        bug.space_ids,
        std::slice::from_ref(&api),
        "its own project isn't another one"
    );
    assert_eq!(
        bug.github_repos,
        ["acme/site"],
        "one name, whatever its case"
    );

    // An edit: a new face, no other projects. It keeps the day it joined.
    mutate(json!({"op": "setHiveBug", "chatId": chat, "species": "moth"}))
        .await
        .unwrap();
    wait_until("the edit wasn't published", || {
        published.borrow().hive[0].species == Species::Moth
    })
    .await;
    let edited = published.borrow().hive[0].clone();
    assert!(edited.space_ids.is_empty() && edited.github_repos.is_empty());
    assert_eq!(edited.created_at, bug.created_at);

    // A side chat can't be a bug.
    let side = uuid::Uuid::new_v4().to_string();
    mutate(json!({"op": "createChat", "chatId": side, "spaceId": web, "parentChatId": chat}))
        .await
        .unwrap();
    assert!(
        mutate(json!({"op": "setHiveBug", "chatId": side, "species": "ant"}))
            .await
            .is_err()
    );

    // A bug never settles: the app's Settle, an agent's archive_chat and a
    // phone all send this, and the engine refuses it with a sentence.
    let settle = json!({"op": "setChatArchived", "chatId": chat, "archived": true});
    let refused = mutate(settle.clone()).await.expect_err("a bug doesn't settle");
    assert!(
        refused.to_string().contains("Checkout is in the Hive, and a bug doesn’t settle"),
        "{refused}"
    );
    assert!(!core.workspace.chat(&chat).unwrap().unwrap().archived);
    // Its crew still settles.
    mutate(json!({"op": "setChatArchived", "chatId": side, "archived": true}))
        .await
        .unwrap();

    // Out of the Hive: the session and its crew stay.
    mutate(json!({"op": "removeHiveBug", "chatId": chat}))
        .await
        .unwrap();
    wait_until("leaving wasn't published", || {
        published.borrow().hive.is_empty()
    })
    .await;
    assert!(core.workspace.chat(&chat).unwrap().is_some());
    assert!(core.workspace.chat(&side).unwrap().is_some());
    // Now a plain session, it settles like one.
    mutate(settle).await.unwrap();
    assert!(core.workspace.chat(&chat).unwrap().unwrap().archived);
}

mod lead {
    //! A bug leads (`halterio_engine::hive`): its run is told so in one line
    //! the transcript doesn't keep, its Halterio server knows its home, and
    //! the home has the guide and the bug's own files. A session that isn't a
    //! bug runs as before.

    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use async_trait::async_trait;
    use futures::{StreamExt, stream::BoxStream};
    use serde_json::json;

    use halterio_doc::{MessagePart, MessageRole};
    use halterio_engine::{EngineCore, HarnessRegistry};
    use halterio_harness::{Harness, HarnessError, RunControls};
    use halterio_proto::{
        AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
        SteeringMode,
    };
    use halterio_rpc::methods;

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
                    text: "On it.".into(),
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

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_bugs_run_is_told_it_leads_and_gets_its_home() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let registry = HarnessRegistry::new();
        registry.register(Arc::new(Capture(requests.clone())));
        let core = EngineCore::assemble(&data, Arc::new(registry), HarnessId::Mock, None)
            .expect("engine core assembles");
        core.sessions.set_ipc_port(27699);
        core.sessions
            .set_ipc_token_file(data.join("ipc-token-agent"));
        let client = halterio_rpc::memory_client(core.rpc_service());
        let mutate = |params: serde_json::Value| client.call(methods::MUTATE, params);

        let mut spaces = Vec::new();
        for name in ["web", "api"] {
            let cwd = dir.path().join(name);
            std::fs::create_dir_all(&cwd).unwrap();
            let space = uuid::Uuid::new_v4().to_string();
            mutate(
                json!({"op": "createSpace", "spaceId": space, "deviceId": core.device_id,
                "path": cwd.to_string_lossy()}),
            )
            .await
            .unwrap();
            spaces.push((space, cwd.to_string_lossy().into_owned()));
        }
        let (web, web_path) = spaces[0].clone();
        let (api, api_path) = spaces[1].clone();
        let config = json!({"harness": "mock", "model": "mock-1", "reasoning": null,
            "sandbox": "workspace-write"});
        let (bug, plain) = (
            uuid::Uuid::new_v4().to_string(),
            uuid::Uuid::new_v4().to_string(),
        );
        for chat in [&bug, &plain] {
            mutate(json!({"op": "createChat", "chatId": chat, "spaceId": web, "config": config}))
                .await
                .unwrap();
        }
        mutate(json!({"op": "renameChat", "chatId": bug, "title": "Checkout"}))
            .await
            .unwrap();
        mutate(
            json!({"op": "setHiveBug", "chatId": bug, "species": "ant", "spaceIds": [api],
            "githubRepos": ["acme/site"]}),
        )
        .await
        .unwrap();

        let dispatch = |chat: String, prompt: &'static str, id: &'static str| {
            let (core, web_path) = (&core, web_path.clone());
            async move {
                core.sessions
                    .dispatch(
                        &chat,
                        HarnessId::Mock,
                        run(prompt, &web_path),
                        Some(id.into()),
                    )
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

        dispatch(bug.clone(), "Ship the new checkout.", "u1").await;
        wait_for(1).await;
        let request = requests.lock().unwrap()[0].clone();
        let home = data.join("hive").join(&bug);
        let home_text = home.to_string_lossy().into_owned();

        // The provider gets the person's message, then one line.
        assert!(
            request.prompt.starts_with(
                "Ship the new checkout.\n\n[Halterio: you are Checkout, a lead in the Hive."
            ),
            "{}",
            request.prompt
        );
        assert!(request.prompt.contains(&format!("{home_text}/LEAD.md")));
        let mcp = request
            .mcp
            .expect("the run carries the halterio MCP server");
        assert_eq!(mcp.env["HALTERIO_HIVE_HOME"], home_text);

        // The home: the guide, and the bug's own files.
        let guide = std::fs::read_to_string(home.join("LEAD.md")).unwrap();
        assert!(guide.starts_with("# How Checkout leads"));
        assert!(guide.contains(&format!("- api ({api_path})")), "{guide}");
        assert!(guide.contains("- acme/site (a GitHub repository, not cloned here)"));
        assert_eq!(
            std::fs::read_to_string(home.join("RULES.md")).unwrap(),
            "# Rules for Checkout\n"
        );
        assert!(home.join("CREW.md").is_file() && home.join("NOTES.md").is_file());
        assert!(
            std::fs::read_to_string(home.join("DIGEST.md"))
                .unwrap()
                .contains("## Needs you")
        );
        assert!(home.join("reports").is_dir());

        // The transcript keeps what the person wrote.
        let entries = core
            .doc_host
            .open(&bug)
            .unwrap()
            .doc()
            .read_entries()
            .unwrap();
        let typed: Vec<String> = entries
            .iter()
            .filter(|entry| entry.role == MessageRole::User)
            .flat_map(|entry| entry.parts.iter())
            .filter_map(|part| match part {
                MessagePart::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(typed, ["Ship the new checkout."]);

        // The agent's own edits survive the next run; the guide is rewritten.
        std::fs::write(
            home.join("RULES.md"),
            "# Rules for Checkout\n- Never push.\n",
        )
        .unwrap();
        std::fs::write(home.join("LEAD.md"), "stale").unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        dispatch(bug.clone(), "/compact", "u2").await;
        wait_for(2).await;
        let second = requests.lock().unwrap()[1].clone();
        assert_eq!(second.prompt, "/compact", "a command stays a command");
        assert!(
            std::fs::read_to_string(home.join("RULES.md"))
                .unwrap()
                .ends_with("- Never push.\n")
        );
        assert!(
            std::fs::read_to_string(home.join("LEAD.md"))
                .unwrap()
                .starts_with("# How Checkout leads")
        );

        // The home over `HiveFiles`: what the Overview lists and opens.
        let listed: halterio_proto::hive::HomeFiles = client
            .call_as(methods::HIVE_FILES, json!({ "chatId": bug }))
            .await
            .unwrap();
        assert_eq!(listed.home, home_text);
        let names: Vec<&str> = listed.files.iter().map(|file| file.name.as_str()).collect();
        assert_eq!(names, ["DIGEST.md", "RULES.md", "CREW.md", "NOTES.md", "JOURNAL.md"]);
        assert!(listed.files[1].preview.ends_with("- Never push.\n"));
        // The turn didn't write its journal entry, so the host wrote a plain one.
        let journal = std::fs::read_to_string(home.join("JOURNAL.md")).unwrap();
        assert!(
            journal.contains("Replied: “On it.” (written by Halterio)"),
            "{journal}"
        );
        let rules: halterio_proto::hive::HomeFileContent = client
            .call_as(
                methods::HIVE_FILES,
                json!({ "chatId": bug, "file": "RULES.md" }),
            )
            .await
            .unwrap();
        assert_eq!(rules.content, "# Rules for Checkout\n- Never push.\n");
        assert!(
            client
                .call(
                    methods::HIVE_FILES,
                    json!({ "chatId": bug, "file": "../ipc-token-agent" })
                )
                .await
                .is_err()
        );
        let none: halterio_proto::hive::HomeFiles = client
            .call_as(methods::HIVE_FILES, json!({ "chatId": plain }))
            .await
            .unwrap();
        assert!(none.files.is_empty() && none.home.is_empty());

        // The digest's Needs you lines are published in the bug's row: its
        // Halterio server does it when the agent writes the digest
        // (`setHiveNeeds`), and the host before a run or a read, for a digest
        // written any other way.
        let published = core.workspace.watch_sidebar_preferences();
        assert!(published.borrow().hive_needs.is_empty(), "an empty digest");
        std::fs::write(
            home.join("DIGEST.md"),
            "# Checkout: digest\n\n## Needs you\n- Pick Stripe or Adyen.\n- Approve #412.\n\n## New\n- Tax rounding is done.\n",
        )
        .unwrap();
        let _: halterio_proto::hive::HomeFiles = client
            .call_as(methods::HIVE_FILES, json!({ "chatId": bug }))
            .await
            .unwrap();
        super::wait_until("the digest wasn't published", || {
            published.borrow().hive_needs.len() == 1
        })
        .await;
        let needs = published.borrow().hive_needs[0].clone();
        assert_eq!(needs.session_id, bug);
        assert_eq!(needs.items, ["Pick Stripe or Adyen.", "Approve #412."]);
        // Answered: the lead takes the item out.
        mutate(json!({"op": "setHiveNeeds", "chatId": bug, "needs": ["Approve #412."]}))
            .await
            .unwrap();
        super::wait_until("the answer wasn't published", || {
            published.borrow().hive_needs[0].items.len() == 1
        })
        .await;
        mutate(json!({"op": "setHiveNeeds", "chatId": bug, "needs": []}))
            .await
            .unwrap();
        super::wait_until("nothing needs the person", || {
            published.borrow().hive_needs.is_empty()
        })
        .await;

        // A session that isn't a bug runs as before.
        dispatch(plain.clone(), "Fix the typo.", "u3").await;
        wait_for(3).await;
        let other = requests.lock().unwrap()[2].clone();
        assert_eq!(other.prompt, "Fix the typo.");
        assert!(!other.mcp.unwrap().env.contains_key("HALTERIO_HIVE_HOME"));
        assert!(!data.join("hive").join(&plain).exists());

        // A crew session: what the person sends it directly carries the
        // lead's rules; the transcript keeps the message; a command and a
        // brief from the lead (which carries the rules already) don't.
        std::fs::write(home.join("CREW.md"), "# Crew\n- Drafts only.\n").unwrap();
        let crew = uuid::Uuid::new_v4().to_string();
        mutate(
            json!({"op": "createChat", "chatId": crew, "spaceId": web, "config": config,
            "parentChatId": bug}),
        )
        .await
        .unwrap();
        dispatch(crew.clone(), "Try the other fix.", "u4").await;
        wait_for(4).await;
        let direct = requests.lock().unwrap()[3].clone();
        assert_eq!(
            direct.prompt,
            "Try the other fix.\n\n[Halterio: you work in Checkout’s crew in the Hive. Its rules \
hold for this message too:\n- Never push.\n- Drafts only.\nNobody typed this.]"
        );
        assert!(!direct.mcp.unwrap().env.contains_key("HALTERIO_HIVE_HOME"));
        let typed: Vec<String> = core
            .doc_host
            .open(&crew)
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
            .collect();
        assert_eq!(typed, ["Try the other fix."]);
        tokio::time::sleep(Duration::from_millis(200)).await;
        dispatch(crew.clone(), "/compact", "u5").await;
        wait_for(5).await;
        assert_eq!(requests.lock().unwrap()[4].prompt, "/compact");
        let brief = "[Message from Halterio chat Checkout (0f3a91c2), your parent. Report back.]\n\nRules for this crew:\n- Never push.\n\nNext.";
        tokio::time::sleep(Duration::from_millis(200)).await;
        dispatch(crew.clone(), brief, "u6").await;
        wait_for(6).await;
        assert_eq!(requests.lock().unwrap()[5].prompt, brief);
    }

    /// H16: a message the person hands to a bug from another session
    /// (`@Checkout` in that session's composer) goes through the bug's queue
    /// like any message: the provider gets it with the hand-off line, the
    /// transcript keeps it without that line.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_message_handed_to_a_bug_gets_the_hand_off_line() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let registry = HarnessRegistry::new();
        registry.register(Arc::new(Capture(requests.clone())));
        let core = EngineCore::assemble(&data, Arc::new(registry), HarnessId::Mock, None)
            .expect("engine core assembles");
        core.sessions.set_ipc_port(27699);
        core.sessions
            .set_ipc_token_file(data.join("ipc-token-agent"));
        let client = halterio_rpc::memory_client(core.rpc_service());
        let mutate = |params: serde_json::Value| client.call(methods::MUTATE, params);

        let cwd = dir.path().join("web");
        std::fs::create_dir_all(&cwd).unwrap();
        let cwd = cwd.to_string_lossy().into_owned();
        let web = uuid::Uuid::new_v4().to_string();
        mutate(json!({"op": "createSpace", "spaceId": web, "deviceId": core.device_id, "path": cwd}))
            .await
            .unwrap();
        let config = json!({"harness": "mock", "model": "mock-1", "reasoning": null,
            "sandbox": "workspace-write"});
        let (bug, source) = (
            uuid::Uuid::new_v4().to_string(),
            uuid::Uuid::new_v4().to_string(),
        );
        for chat in [&bug, &source] {
            mutate(json!({"op": "createChat", "chatId": chat, "spaceId": web, "config": config}))
                .await
                .unwrap();
        }
        mutate(json!({"op": "renameChat", "chatId": bug, "title": "Checkout"}))
            .await
            .unwrap();
        mutate(json!({"op": "setHiveBug", "chatId": bug, "species": "ant"}))
            .await
            .unwrap();

        let text = halterio_proto::hive_handoff::handoff_message(
            &format!(
                "{} the coupon test flakes on CI.",
                halterio_proto::hive_handoff::mention_link("Checkout", &bug).unwrap()
            ),
            Some(("Fix login", &source)),
        );
        // As the desktop sends it: the bug's queue, held for a turn's end,
        // no time.
        client
            .call(
                methods::QUEUE_MESSAGE,
                json!({ "chatId": bug, "text": text, "holdForTurnEnd": true }),
            )
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while requests.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the idle bug's queue sent it");
        let request = requests.lock().unwrap()[0].clone();
        let home = data.join("hive").join(&bug);
        assert!(
            request.prompt.starts_with(&format!(
                "[Handed to you by the person from Halterio chat “Fix login” ({}). Read that \
session with the Halterio `read_chat` tool, chat {source}, if you need more.]\n\nCheckout the \
coupon test flakes on CI.\n\n[Halterio: you are Checkout, a lead in the Hive. Your guide is ",
                &source[..8]
            )),
            "{}",
            request.prompt
        );
        assert!(request.prompt.contains(&format!("{}/LEAD.md", home.display())));
        assert!(
            request
                .prompt
                .ends_with("The person handed you this from another session: take it on as a \
lead would, read that session if you need more, and save a rule only if the message says it is \
one. Nobody typed this line.]"),
            "{}",
            request.prompt
        );

        // The transcript keeps the header and the message, not the line.
        let entries = core
            .doc_host
            .open(&bug)
            .unwrap()
            .doc()
            .read_entries()
            .unwrap();
        let typed: Vec<String> = entries
            .iter()
            .filter(|entry| entry.role == MessageRole::User)
            .flat_map(|entry| entry.parts.iter())
            .filter_map(|part| match part {
                MessagePart::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(typed, [text.clone()]);
        // The session it came from got nothing.
        let source_entries = core
            .doc_host
            .open(&source)
            .unwrap()
            .doc()
            .read_entries()
            .unwrap();
        assert!(source_entries.is_empty());
        assert_eq!(requests.lock().unwrap().len(), 1);
        // The bug's row preview says where it came from and what it says:
        // the header alone is longer than the 120 characters kept. (The
        // mock's answer has replaced it by now: note the message again.)
        core.workspace.note_message(&bug, &text);
        let row = core
            .workspace
            .read_chats()
            .unwrap()
            .into_iter()
            .find(|chat| chat.id == bug)
            .unwrap();
        assert_eq!(
            row.last_message_preview.as_deref(),
            Some("From Fix login: Checkout the coupon test flakes on CI.")
        );
    }

    /// H6: what a bug is for is its row's, set from the dialog
    /// (`setHiveBug purpose`) or by its lead (`setHivePurpose`), kept by an
    /// edit that doesn't name it, and in the guide before every run.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_bugs_purpose_is_kept_and_in_its_guide_every_run() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let registry = HarnessRegistry::new();
        registry.register(Arc::new(Capture(requests.clone())));
        let core = EngineCore::assemble(&data, Arc::new(registry), HarnessId::Mock, None)
            .expect("engine core assembles");
        core.sessions.set_ipc_port(27699);
        core.sessions
            .set_ipc_token_file(data.join("ipc-token-agent"));
        let client = halterio_rpc::memory_client(core.rpc_service());
        let mutate = |params: serde_json::Value| client.call(methods::MUTATE, params);

        let cwd = dir.path().join("web");
        std::fs::create_dir_all(&cwd).unwrap();
        let cwd = cwd.to_string_lossy().into_owned();
        let web = uuid::Uuid::new_v4().to_string();
        mutate(json!({"op": "createSpace", "spaceId": web, "deviceId": core.device_id, "path": cwd}))
            .await
            .unwrap();
        let config = json!({"harness": "mock", "model": "mock-1", "reasoning": null,
            "sandbox": "workspace-write"});
        let (bug, plain) = (
            uuid::Uuid::new_v4().to_string(),
            uuid::Uuid::new_v4().to_string(),
        );
        for chat in [&bug, &plain] {
            mutate(json!({"op": "createChat", "chatId": chat, "spaceId": web, "config": config}))
                .await
                .unwrap();
        }
        mutate(json!({"op": "renameChat", "chatId": bug, "title": "Checkout"}))
            .await
            .unwrap();
        mutate(json!({"op": "setHiveBug", "chatId": bug, "species": "ant",
            "purpose": "Keep checkout\n green"}))
        .await
        .unwrap();
        let published = core.workspace.watch_sidebar_preferences();
        super::wait_until("the purpose wasn't published", || {
            published.borrow().hive.first().and_then(|b| b.purpose.clone()).as_deref()
                == Some("Keep checkout green")
        })
        .await;

        let lead_md = data.join("hive").join(&bug).join("LEAD.md");
        // The guide as the `count`th run left it.
        let guide_after = |count: usize, prompt: &'static str| {
            let (core, cwd, bug, requests, lead_md) =
                (&core, cwd.clone(), bug.clone(), requests.clone(), lead_md.clone());
            async move {
                tokio::time::sleep(Duration::from_millis(200)).await;
                core.sessions
                    .dispatch(&bug, HarnessId::Mock, run(prompt, &cwd), Some(format!("p{count}")))
                    .await
                    .unwrap();
                tokio::time::timeout(Duration::from_secs(10), async {
                    while requests.lock().unwrap().len() < count {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .expect("the run started");
                std::fs::read_to_string(lead_md).unwrap()
            }
        };

        let guide = guide_after(1, "Start with the cart.").await;
        assert!(guide.contains("What you are for: Keep checkout green\n"), "{guide}");
        assert_eq!(
            halterio_proto::hive::purpose_from_guide(&guide).as_deref(),
            Some("Keep checkout green")
        );

        // An edit that doesn't name it keeps it.
        mutate(json!({"op": "setHiveBug", "chatId": bug, "species": "moth"}))
            .await
            .unwrap();
        super::wait_until("the edit wasn't published", || {
            published.borrow().hive[0].species == halterio_proto::hive::Species::Moth
        })
        .await;
        assert_eq!(
            published.borrow().hive[0].purpose.as_deref(),
            Some("Keep checkout green")
        );

        // The lead saves a new one: the next run's guide has it.
        mutate(json!({"op": "setHivePurpose", "chatId": bug, "purpose": "Ship refunds"}))
            .await
            .unwrap();
        let guide = guide_after(2, "Go on.").await;
        assert!(guide.contains("What you are for: Ship refunds\n"), "{guide}");
        assert!(!guide.contains("Keep checkout green"));

        // Cleared from the dialog: the guide asks the lead to save one.
        mutate(json!({"op": "setHiveBug", "chatId": bug, "species": "moth", "purpose": ""}))
            .await
            .unwrap();
        super::wait_until("the clear wasn't published", || {
            published.borrow().hive[0].purpose.is_none()
        })
        .await;
        let guide = guide_after(3, "And now?").await;
        assert!(guide.contains("What you are for: not saved yet."), "{guide}");

        // Only a bug has a purpose.
        assert!(
            mutate(json!({"op": "setHivePurpose", "chatId": plain, "purpose": "x"}))
                .await
                .is_err()
        );
    }

    /// H17: a playbook the lead wrote in its home is listed and served over
    /// `HiveFiles`, and the next run's guide names it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_bugs_playbooks_are_in_its_files_and_its_guide() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let registry = HarnessRegistry::new();
        registry.register(Arc::new(Capture(requests.clone())));
        let core = EngineCore::assemble(&data, Arc::new(registry), HarnessId::Mock, None)
            .expect("engine core assembles");
        core.sessions.set_ipc_port(27699);
        core.sessions
            .set_ipc_token_file(data.join("ipc-token-agent"));
        let client = halterio_rpc::memory_client(core.rpc_service());
        let mutate = |params: serde_json::Value| client.call(methods::MUTATE, params);

        let cwd = dir.path().join("web");
        std::fs::create_dir_all(&cwd).unwrap();
        let cwd = cwd.to_string_lossy().into_owned();
        let web = uuid::Uuid::new_v4().to_string();
        mutate(json!({"op": "createSpace", "spaceId": web, "deviceId": core.device_id, "path": cwd}))
            .await
            .unwrap();
        let config = json!({"harness": "mock", "model": "mock-1", "reasoning": null,
            "sandbox": "workspace-write"});
        let bug = uuid::Uuid::new_v4().to_string();
        mutate(json!({"op": "createChat", "chatId": bug, "spaceId": web, "config": config}))
            .await
            .unwrap();
        mutate(json!({"op": "renameChat", "chatId": bug, "title": "Checkout"}))
            .await
            .unwrap();
        mutate(json!({"op": "setHiveBug", "chatId": bug, "species": "ant"}))
            .await
            .unwrap();

        let home = data.join("hive").join(&bug);
        let guide_after = |count: usize, prompt: &'static str| {
            let (core, cwd, bug, requests, home) =
                (&core, cwd.clone(), bug.clone(), requests.clone(), home.clone());
            async move {
                tokio::time::sleep(Duration::from_millis(200)).await;
                core.sessions
                    .dispatch(&bug, HarnessId::Mock, run(prompt, &cwd), Some(format!("p{count}")))
                    .await
                    .unwrap();
                tokio::time::timeout(Duration::from_secs(10), async {
                    while requests.lock().unwrap().len() < count {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .expect("the run started");
                std::fs::read_to_string(home.join("LEAD.md")).unwrap()
            }
        };

        let guide = guide_after(1, "Start with the cart.").await;
        assert!(!guide.contains("## Your playbooks"), "none yet");
        assert!(guide.contains("`playbooks/` (`playbook` with `name`)"));
        assert!(!home.join("playbooks").exists(), "the folder comes with the first one");

        // The lead writes one (its Halterio server's `hive_file playbook`).
        let text = halterio_proto::hive::playbook_file(
            "release",
            "How we cut a release here\n\n# Release\n- Bump the version in Cargo.toml.\n- Tag from main.\n",
        )
        .unwrap();
        std::fs::create_dir_all(home.join("playbooks/release")).unwrap();
        std::fs::write(home.join("playbooks/release/SKILL.md"), &text).unwrap();
        std::fs::write(
            home.join("reports/fix-it-0f3a91c2.md"),
            "# Fix it\n\nDone.\n",
        )
        .unwrap();

        let listed: halterio_proto::hive::HomeFiles = client
            .call_as(methods::HIVE_FILES, json!({ "chatId": bug }))
            .await
            .unwrap();
        let names: Vec<&str> = listed.files.iter().map(|file| file.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "DIGEST.md",
                "RULES.md",
                "CREW.md",
                "NOTES.md",
                "JOURNAL.md",
                "playbooks/release/SKILL.md",
                "reports/fix-it-0f3a91c2.md",
            ]
        );
        assert!(listed.files[5].preview.starts_with("How we cut a release here\n\n# Release"));
        let read: halterio_proto::hive::HomeFileContent = client
            .call_as(
                methods::HIVE_FILES,
                json!({ "chatId": bug, "file": "playbooks/release/SKILL.md" }),
            )
            .await
            .unwrap();
        assert_eq!(read.content, text);
        assert!(
            client
                .call(
                    methods::HIVE_FILES,
                    json!({ "chatId": bug, "file": "playbooks/../RULES.md" })
                )
                .await
                .is_err()
        );

        let guide = guide_after(2, "Cut 1.2.").await;
        assert!(
            guide.contains("## Your playbooks\n\nPut `Playbook: <name>` on a line of its own"),
            "{guide}"
        );
        assert!(guide.contains("\n- release: How we cut a release here\n"), "{guide}");
        // The crew stays at the end of the guide, as its own text says.
        assert!(
            guide.find("## Your playbooks").unwrap() < guide.find("## Crew now").expect("a crew table"),
            "{guide}"
        );
    }

    /// H12: the engine keeps the crew for the lead. The guide ends with
    /// "Crew now" from the sessions and, from the second turn, "Since your
    /// last turn", counted from the start of the turn before: a `HiveFiles`
    /// read or a command rewrites the guide but starts no turn.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_guide_keeps_the_crew_for_the_lead() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let registry = HarnessRegistry::new();
        registry.register(Arc::new(Capture(requests.clone())));
        let core = EngineCore::assemble(&data, Arc::new(registry), HarnessId::Mock, None)
            .expect("engine core assembles");
        core.sessions.set_ipc_port(27699);
        core.sessions
            .set_ipc_token_file(data.join("ipc-token-agent"));
        let client = halterio_rpc::memory_client(core.rpc_service());
        let mutate = |params: serde_json::Value| client.call(methods::MUTATE, params);

        let cwd = dir.path().join("web");
        std::fs::create_dir_all(&cwd).unwrap();
        let cwd = cwd.to_string_lossy().into_owned();
        let web = uuid::Uuid::new_v4().to_string();
        mutate(json!({"op": "createSpace", "spaceId": web, "deviceId": core.device_id, "path": cwd}))
            .await
            .unwrap();
        let config = json!({"harness": "mock", "model": "mock-1", "reasoning": null,
            "sandbox": "workspace-write"});
        let bug = uuid::Uuid::new_v4().to_string();
        mutate(json!({"op": "createChat", "chatId": bug, "spaceId": web, "config": config}))
            .await
            .unwrap();
        mutate(json!({"op": "renameChat", "chatId": bug, "title": "Checkout"}))
            .await
            .unwrap();
        mutate(json!({"op": "setHiveBug", "chatId": bug, "species": "ant"}))
            .await
            .unwrap();
        let (totals, coupons) = (
            uuid::Uuid::new_v4().to_string(),
            uuid::Uuid::new_v4().to_string(),
        );
        for (chat, title) in [(&totals, "Cart totals"), (&coupons, "Coupon codes")] {
            mutate(json!({"op": "createChat", "chatId": chat, "spaceId": web, "config": config,
                "parentChatId": bug}))
            .await
            .unwrap();
            mutate(json!({"op": "renameChat", "chatId": chat, "title": title}))
                .await
                .unwrap();
        }

        let home = data.join("hive").join(&bug);
        let lead_md = home.join("LEAD.md");
        let turn_started = || -> i64 {
            let turns: serde_json::Value =
                serde_json::from_slice(&std::fs::read(home.join(".lead-turn.json")).unwrap())
                    .unwrap();
            turns["turnStartedMs"].as_i64().unwrap()
        };
        let guide_after = |count: usize, prompt: &'static str| {
            let (core, cwd, bug, requests, lead_md) =
                (&core, cwd.clone(), bug.clone(), requests.clone(), lead_md.clone());
            async move {
                tokio::time::sleep(Duration::from_millis(200)).await;
                core.sessions
                    .dispatch(&bug, HarnessId::Mock, run(prompt, &cwd), Some(format!("k{count}")))
                    .await
                    .unwrap();
                tokio::time::timeout(Duration::from_secs(10), async {
                    while requests.lock().unwrap().len() < count {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .expect("the run started");
                std::fs::read_to_string(lead_md).unwrap()
            }
        };

        // The first turn: the crew, and nothing to compare with yet.
        let guide = guide_after(1, "Start with the cart.").await;
        let crew_now = &guide[guide.find("## Crew now").expect("a crew table")..];
        assert!(crew_now.contains("| Session | Chat | State | Pull request | Last report |"), "{guide}");
        let short = |id: &str| id.chars().take(8).collect::<String>();
        assert!(
            crew_now.contains(&format!("| Cart totals | `{}` | idle | — | — |", short(&totals))),
            "{guide}"
        );
        assert!(crew_now.contains(&format!("| Coupon codes | `{}` | idle |", short(&coupons))));
        assert!(!guide.contains("## Since your last turn"), "{guide}");
        assert!(!guide.contains("## In progress"));
        let first = turn_started();

        // A report is kept for one, the other is settled.
        std::fs::write(
            home.join("reports").join(format!("cart-totals-{}.md", short(&totals))),
            "# Cart totals\n\nDone.\n",
        )
        .unwrap();
        mutate(json!({"op": "setChatArchived", "chatId": coupons, "archived": true}))
            .await
            .unwrap();
        let guide = guide_after(2, "[Report from a Halterio side chat you started. Nobody typed this.]\nDone.").await;
        let second = turn_started();
        assert!(second > first);
        let since = &guide[guide.find("## Since your last turn").expect("since, from the second turn")..];
        assert!(
            since.contains(&format!("- Report kept: reports/cart-totals-{}.md.", short(&totals))),
            "{guide}"
        );
        assert!(since.contains("- Coupon codes left the crew (settled, released or deleted)."));
        assert!(since.contains("- Cart totals: idle → done."), "{guide}");
        assert!(guide.contains(&format!(
            "| Cart totals | `{}` | done | — | reports/cart-totals-{}.md, just now |",
            short(&totals),
            short(&totals)
        )));
        assert!(!guide[guide.find("## Crew now").unwrap()..].contains("| Coupon codes |"));
        // The run was told where the crew is.
        let report = requests.lock().unwrap()[1].prompt.clone();
        assert!(report.contains("don't copy it into your notes"), "{report}");

        // Reading the home rewrites the guide but starts no turn: the
        // Overview polls it while it's open.
        let listed: halterio_proto::hive::HomeFiles = client
            .call_as(methods::HIVE_FILES, json!({ "chatId": bug }))
            .await
            .unwrap();
        assert!(
            listed.files.iter().all(|file| !file.name.contains("lead-turn")),
            "the bookkeeping isn't the bug's file"
        );
        assert!(
            client
                .call(methods::HIVE_FILES, json!({ "chatId": bug, "file": ".lead-turn.json" }))
                .await
                .is_err()
        );
        assert_eq!(turn_started(), second);
        let reread = std::fs::read_to_string(&lead_md).unwrap();
        assert!(reread.contains("- Coupon codes left the crew"), "{reread}");

        // Nor does a command for the harness.
        let guide = guide_after(3, "/compact").await;
        assert_eq!(requests.lock().unwrap()[2].prompt, "/compact");
        assert_eq!(turn_started(), second);
        assert!(guide.contains("- Report kept: reports/cart-totals-"), "{guide}");

        // The next real turn compares with the second: nothing changed.
        let guide = guide_after(4, "Go on.").await;
        let fourth = turn_started();
        assert!(fourth > second);
        assert!(
            guide.contains("## Since your last turn\n\nNothing changed in your crew.\n"),
            "{guide}"
        );

        // A retry of that same message (a start retry, a turn retried after
        // a provider error, a resend after a plan limit) is the same turn.
        tokio::time::sleep(Duration::from_millis(200)).await;
        core.sessions
            .dispatch(&bug, HarnessId::Mock, run("Go on.", &cwd), Some("k4".into()))
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while requests.lock().unwrap().len() < 5 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the retry started");
        assert_eq!(turn_started(), fourth);
    }
}

mod crew {
    //! H4: a session that already exists joins a bug's crew and leaves it
    //! (`Mutate adoptIntoCrew | releaseFromCrew`). Its Halterio server knows
    //! its new parent from its next turn, so it gets `report_result`, and
    //! released it doesn't: a runtime parked between turns with the old
    //! parent is replaced, while an unchanged one stays warm. The rules
    //! themselves are tested in `halterio_doc::registry::hive_crew`.

    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use async_trait::async_trait;
    use futures::{StreamExt, stream::BoxStream};
    use serde_json::json;

    use halterio_engine::{EngineCore, HarnessRegistry};
    use halterio_harness::{Harness, HarnessError, RunControls};
    use halterio_proto::{
        AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
        SteeringMode,
    };
    use halterio_rpc::methods;

    /// A harness whose runtime parks between turns, as Claude's does: each
    /// request is a new runtime, and later turns come through its mailbox.
    struct Parking {
        started: Arc<Mutex<Vec<RunRequest>>>,
        turns: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl Harness for Parking {
        fn id(&self) -> HarnessId {
            HarnessId::Mock
        }
        fn display_name(&self) -> &str {
            "Parking"
        }
        fn supports_steering(&self) -> bool {
            true
        }
        fn steering_mode(&self) -> SteeringMode {
            SteeringMode::StepBoundary
        }
        fn reasoning_levels(&self) -> &[ReasoningLevel] {
            &[ReasoningLevel::Medium]
        }
        async fn models(&self) -> Result<Vec<Model>, HarnessError> {
            Ok(vec![])
        }
        async fn run(
            &self,
            request: RunRequest,
            controls: RunControls,
        ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
            self.started.lock().unwrap().push(request);
            let turns = self.turns.clone();
            let (tx, rx) = tokio::sync::mpsc::channel::<Result<AgentEvent, HarnessError>>(32);
            let mut steering = controls.steering;
            tokio::spawn(async move {
                let turn = || {
                    [
                        AgentEvent::TextDelta {
                            text: "Done.".into(),
                        },
                        AgentEvent::Done {
                            status: DoneStatus::Completed,
                            result: None,
                            error: None,
                            session_id: Some("provider-session".into()),
                        },
                    ]
                };
                let started = AgentEvent::SessionStarted {
                    harness: HarnessId::Mock,
                    model: "mock-1".into(),
                    tools: vec![],
                    cwd: "/tmp".into(),
                    session_id: "provider-session".into(),
                    assistant_message_id: "a-0".into(),
                };
                for event in std::iter::once(started).chain(turn()) {
                    if tx.send(Ok(event)).await.is_err() {
                        return;
                    }
                }
                turns.fetch_add(1, Ordering::SeqCst);
                while let Some(steer) = steering.recv().await {
                    let boundary = AgentEvent::Steered {
                        assistant_message_id: None,
                        next_assistant_message_id: steer.message_id.map(|id| format!("a-{id}")),
                    };
                    if tx.send(Ok(boundary)).await.is_err() {
                        return;
                    }
                    for event in turn() {
                        if tx.send(Ok(event)).await.is_err() {
                            return;
                        }
                    }
                    turns.fetch_add(1, Ordering::SeqCst);
                }
            });
            Ok(futures::stream::unfold(rx, |mut rx| async move {
                rx.recv().await.map(|event| (event, rx))
            })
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

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_session_joins_a_crew_and_is_released() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let started = Arc::new(Mutex::new(Vec::new()));
        let turns = Arc::new(AtomicUsize::new(0));
        let registry = HarnessRegistry::new();
        registry.register(Arc::new(Parking {
            started: started.clone(),
            turns: turns.clone(),
        }));
        let core = EngineCore::assemble(&data, Arc::new(registry), HarnessId::Mock, None)
            .expect("engine core assembles");
        core.sessions.set_ipc_port(27698);
        core.sessions
            .set_ipc_token_file(data.join("ipc-token-agent"));
        let client = halterio_rpc::memory_client(core.rpc_service());
        let mutate = |params: serde_json::Value| client.call(methods::MUTATE, params);

        let mut spaces = Vec::new();
        for name in ["web", "lab"] {
            let cwd = dir.path().join(name);
            std::fs::create_dir_all(&cwd).unwrap();
            let space = uuid::Uuid::new_v4().to_string();
            mutate(
                json!({"op": "createSpace", "spaceId": space, "deviceId": core.device_id,
                "path": cwd.to_string_lossy()}),
            )
            .await
            .unwrap();
            spaces.push((space, cwd.to_string_lossy().into_owned()));
        }
        let (web, web_path) = spaces[0].clone();
        let (lab, _) = spaces[1].clone();
        let config = json!({"harness": "mock", "model": "mock-1", "reasoning": null,
            "sandbox": "workspace-write"});
        let [bug, session, elsewhere] = std::array::from_fn(|_| uuid::Uuid::new_v4().to_string());
        for (chat, space, title) in [
            (&bug, &web, "Checkout"),
            (&session, &web, "Fix login"),
            (&elsewhere, &lab, "Try a thing"),
        ] {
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

        let parent_of = |chat: &str| core.workspace.chat(chat).unwrap().unwrap().parent_chat_id;
        // Send one message and wait for its turn to end; then how many
        // runtimes have started, and the last one's Halterio server env.
        let mut sent = 0;
        let mut send = async |prompt: &'static str| {
            sent += 1;
            core.sessions
                .dispatch(
                    &session,
                    HarnessId::Mock,
                    run(prompt, &web_path),
                    Some(format!("u{sent}")),
                )
                .await
                .unwrap();
            tokio::time::timeout(Duration::from_secs(10), async {
                while turns.load(Ordering::SeqCst) < sent {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("the turn ended");
            // Let it park: a message that meets the turn still in flight
            // joins it, whatever changed since.
            tokio::time::timeout(Duration::from_secs(10), async {
                while core.sessions.turn_in_flight(&session) {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("the session parked");
            let started = started.lock().unwrap();
            let last = started.last().unwrap().clone();
            (
                started.len(),
                last.mcp.expect("the halterio MCP server").env,
            )
        };

        // On its own: no parent on its server; the next turn stays warm.
        let (runtimes, env) = send("Fix the login redirect.").await;
        assert_eq!(runtimes, 1);
        assert!(!env.contains_key("HALTERIO_PARENT_CHAT_ID"));
        assert_eq!(send("And the error text.").await.0, 1, "warm");

        // Into the crew: the row names the bug, and the parked runtime is
        // replaced so the next turn's server does too.
        mutate(json!({"op": "adoptIntoCrew", "chatId": session, "bugChatId": bug}))
            .await
            .unwrap();
        assert_eq!(parent_of(&session).as_deref(), Some(bug.as_str()));
        mutate(json!({"op": "adoptIntoCrew", "chatId": session, "bugChatId": bug}))
            .await
            .expect("again is fine");
        let (runtimes, env) = send("And the logout one.").await;
        assert_eq!(runtimes, 2, "a new runtime for the new parent");
        assert_eq!(env["HALTERIO_PARENT_CHAT_ID"], bug);
        assert_eq!(send("Then report.").await.0, 2, "warm in the crew");

        // What Capy refuses, with a sentence for the person.
        let refusal = |result: Result<serde_json::Value, halterio_rpc::RpcError>| {
            result.expect_err("refused").to_string()
        };
        let why = refusal(
            mutate(json!({"op": "adoptIntoCrew", "chatId": elsewhere, "bugChatId": bug})).await,
        );
        assert!(
            why.contains("“Try a thing” is in “lab”, and “Checkout” doesn’t work there"),
            "{why}"
        );
        let why = refusal(
            mutate(json!({"op": "adoptIntoCrew", "chatId": bug, "bugChatId": session})).await,
        );
        assert!(why.contains("isn’t in the Hive"), "{why}");
        let why = refusal(
            mutate(json!({"op": "releaseFromCrew", "chatId": session, "bugChatId": elsewhere}))
                .await,
        );
        assert!(why.contains("isn’t in your crew"), "{why}");

        // Released: a top-level session again, with its history, and its
        // next runtime has no parent.
        mutate(json!({"op": "releaseFromCrew", "chatId": session}))
            .await
            .unwrap();
        assert_eq!(parent_of(&session), None);
        let (runtimes, env) = send("One more.").await;
        assert_eq!(runtimes, 3);
        assert!(!env.contains_key("HALTERIO_PARENT_CHAT_ID"));
        let entries = core
            .doc_host
            .open(&session)
            .unwrap()
            .doc()
            .read_entries()
            .unwrap();
        assert!(
            entries.len() >= 10,
            "it keeps its history: {}",
            entries.len()
        );
        drop(send);
        core.shutdown().await;
    }
}
