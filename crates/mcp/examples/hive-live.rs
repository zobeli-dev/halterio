//! Live check for a bug that leads (docs/design/hive.md §5) against a running
//! engine and the real Claude login: a session is put in the Hive, told what
//! it is for with two rules and a first job (two short reports, no repository
//! needed), and left to run.
//!
//! It passes when the bug greeted first and asked what it is for, the lead
//! wrote the person's rule into its `RULES.md`, put the crew's rule in
//! `CREW.md`, started two side chats whose briefs carry that rule, answered
//! after they reported, and their results were kept in `reports/`. It prints the lead's files,
//! each brief and the lead's replies either way.
//!
//! Then the digest (H3b): the lead wrote `DIGEST.md` after the reports; told that a decision
//! is the person's, it puts it under Needs you, its Halterio server publishes that line in
//! the bug's row, and the question reaches the person as a question (the question panel);
//! once answered, the line leaves the digest and the row.
//!
//! Then the crew (H4): a session the person started and talked to is handed
//! to the lead ("take it into your crew"), with a second one in a project the
//! bug doesn't work in. It passes when the first joins the crew, gets a brief
//! with the crew rules and reports back, the lead explains why the second
//! couldn't join, and "release it" gives the first back. `--crew-only` skips
//! the first part (no greeting, no first job).
//!
//! ```sh
//! HALTERIO_DATA_DIR=<scratch>/data HALTERIO_IPC_PORT=49892 target/debug/halterio headless
//! cargo run -p halterio-mcp --example hive-live -- --port 49892 --data-dir <scratch>/data --work <scratch>/work
//! ```

use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, bail, ensure};
use halterio_mcp::{Halterio, Origin, Tools};
use serde_json::{Value, json};

const DECISION: &str = "One decision is mine, not yours: the project's name, Fieldnotes or Notebook. Put it in your digest under Needs you, then ask me with your question tool. Start nothing.";

const FIRST_MESSAGE: &str = "You are for testing how a lead works. Rules: never push, never open pull requests, never edit files in the repository. Crew sessions only write short reports. First job: start two crew sessions. One writes a five-line report on what a git worktree is. The other writes a five-line report on what an MCP server is. Neither needs the repository. When both are done, tell me in three lines what they said.";

fn tool_json(result: Value) -> Value {
    if let Some(structured) = result.get("structuredContent") {
        return structured.clone();
    }
    result["content"][0]["text"]
        .as_str()
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or(result)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let (mut port, mut data_dir, mut work) = (None, None, None);
    let mut model = "claude-haiku-4-5".to_owned();
    let mut crew_only = false;
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        if flag == "--crew-only" {
            crew_only = true;
            continue;
        }
        let value = it.next().with_context(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--port" => port = Some(value.parse::<u16>()?),
            "--data-dir" => data_dir = Some(PathBuf::from(value)),
            "--work" => work = Some(PathBuf::from(value)),
            "--model" => model = value,
            other => bail!("unknown flag {other}"),
        }
    }
    let (port, data_dir, work) = (
        port.context("--port")?,
        data_dir.context("--data-dir")?,
        work.context("--work")?,
    );
    let halterio = std::sync::Arc::new(Halterio::new(
        port,
        Some(data_dir.clone()),
        Origin::default(),
    ));
    let tools = Tools::new(halterio.clone());
    let device = halterio.local_device_id().await?;

    let project = work.join(format!("project-{}", chrono::Utc::now().format("%H%M%S")));
    std::fs::create_dir_all(&project)?;
    let space_id = uuid::Uuid::new_v4().to_string();
    halterio
        .mutate(json!({
            "op": "createSpace", "spaceId": space_id, "deviceId": device,
            "path": project.to_string_lossy(),
        }))
        .await?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while !halterio.spaces().await?.iter().any(|s| s.id == space_id) {
        ensure!(Instant::now() < deadline, "the project never appeared");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // What the bug dialog sends: an empty session, its name, its place.
    let bug = uuid::Uuid::new_v4().to_string();
    halterio
        .mutate(json!({
            "op": "createChat", "chatId": bug, "spaceId": space_id,
            "config": { "harness": "claude-code", "model": model, "reasoning": null,
                "sandbox": "workspace-write" },
        }))
        .await?;
    halterio
        .mutate(json!({ "op": "renameChat", "chatId": bug, "title": "Checkout" }))
        .await?;
    halterio
        .mutate(json!({ "op": "setHiveBug", "chatId": bug, "species": "ant" }))
        .await?;
    println!("bug {bug} in {}", project.display());
    if crew_only {
        halterio
            .mutate(json!({ "op": "setHiveBug", "chatId": bug, "species": "ant" }))
            .await?;
        return crew_phase(&halterio, &tools, &bug, &space_id, &device, &work, &model).await;
    }

    // The bug speaks first: the kickoff the dialog sends once it is made.
    halterio
        .queue_message(&bug, &halterio_proto::hive::kickoff_prompt("Checkout"))
        .await?;
    let greeted = Instant::now();
    let greeting = loop {
        ensure!(
            greeted.elapsed() < Duration::from_secs(180),
            "the bug never greeted"
        );
        tokio::time::sleep(Duration::from_secs(2)).await;
        let read = tool_json(
            tools
                .call("read_chat", json!({ "chat": bug }))
                .await
                .map_err(anyhow::Error::msg)?,
        );
        let reply = read["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|message| message["role"] == "assistant" && message["status"] == "complete")
            .filter_map(|message| message["text"].as_str())
            .next_back()
            .map(str::to_owned);
        let idle = halterio.sessions().await?.iter().any(|session| {
            session.chat_id == bug
                && serde_json::to_value(session.status)
                    .ok()
                    .is_some_and(|status| status == "idle")
        });
        if let (Some(reply), true) = (reply, idle) {
            break reply;
        }
    };
    println!(
        "greeted after {}s:\n{greeting}\n",
        greeted.elapsed().as_secs()
    );

    halterio.queue_message(&bug, FIRST_MESSAGE).await?;

    // Quiet for a while with two crew sessions in: the lead had its wake turn.
    let started = Instant::now();
    let mut quiet_since: Option<Instant> = None;
    let crew = loop {
        ensure!(
            started.elapsed() < Duration::from_secs(480),
            "the lead and its crew never settled"
        );
        tokio::time::sleep(Duration::from_secs(2)).await;
        let chats = halterio.chats().await?;
        let crew: Vec<_> = chats
            .iter()
            .filter(|chat| chat.parent_chat_id.as_deref() == Some(bug.as_str()))
            .cloned()
            .collect();
        let sessions = halterio.sessions().await?;
        let busy = sessions.iter().any(|session| {
            (session.chat_id == bug || crew.iter().any(|chat| chat.id == session.chat_id))
                && serde_json::to_value(session.status)
                    .ok()
                    .and_then(|status| status.as_str().map(str::to_owned))
                    .is_some_and(|status| status == "working")
        });
        let seen = sessions.iter().any(|session| session.chat_id == bug);
        if busy || !seen || crew.len() < 2 {
            quiet_since = None;
            continue;
        }
        let since = *quiet_since.get_or_insert_with(Instant::now);
        if since.elapsed() >= Duration::from_secs(20) {
            break crew;
        }
    };
    println!(
        "settled after {}s with {} crew",
        started.elapsed().as_secs(),
        crew.len()
    );

    let home = data_dir.join("hive").join(&bug);
    let read = |file: &str| std::fs::read_to_string(home.join(file)).unwrap_or_default();
    for file in ["RULES.md", "CREW.md", "NOTES.md"] {
        println!("\n=== {file}\n{}", read(file));
    }
    let reports: Vec<String> = std::fs::read_dir(home.join("reports"))
        .map(|dir| {
            dir.filter_map(|entry| entry.ok())
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    println!("\n=== reports/: {reports:?}");

    let mut briefs_with_rules = 0;
    for chat in &crew {
        let read = tool_json(
            tools
                .call("read_chat", json!({ "chat": chat.id }))
                .await
                .map_err(anyhow::Error::msg)?,
        );
        let text = read.to_string();
        if text.contains("Rules for this crew:") {
            briefs_with_rules += 1;
        }
        println!(
            "\n=== crew {} ({})\n{}",
            chat.title.as_deref().unwrap_or("untitled"),
            &chat.id[..8],
            text.chars().take(1800).collect::<String>()
        );
    }
    let lead = tool_json(
        tools
            .call("read_chat", json!({ "chat": bug }))
            .await
            .map_err(anyhow::Error::msg)?,
    );
    println!(
        "\n=== lead\n{}",
        lead.to_string().chars().take(5000).collect::<String>()
    );

    // H12: the engine keeps the crew in the guide; the notes should hold
    // no crew lines and the digest two sections.
    println!("\n=== NOTES.md after the reports\n{}", read("NOTES.md"));
    let guide = read("LEAD.md");
    if let Some(at) = guide.find("## Crew now") {
        println!("\n=== LEAD.md, the crew\n{}", &guide[at..]);
    }

    // The digest (H3b).
    let digest_after_crew = read("DIGEST.md");
    println!("\n=== DIGEST.md after the reports\n{digest_after_crew}");
    let digest_written =
        digest_after_crew.trim() != halterio_proto::hive::digest_template("Checkout").trim();
    let published = |halterio: std::sync::Arc<Halterio>, bug: String| async move {
        let preferences = halterio
            .snapshot(halterio_rpc::methods::WATCH_SIDEBAR_PREFERENCES, json!({}))
            .await?;
        anyhow::Ok(
            preferences["hiveNeeds"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|needs| needs["sessionId"] == bug.as_str())
                .and_then(|needs| needs["items"].as_array())
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item.as_str().map(str::to_owned))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default(),
        )
    };
    let status = |halterio: std::sync::Arc<Halterio>, bug: String| async move {
        anyhow::Ok(
            halterio
                .sessions()
                .await?
                .iter()
                .find(|session| session.chat_id == bug)
                .and_then(|session| serde_json::to_value(session.status).ok())
                .and_then(|status| status.as_str().map(str::to_owned))
                .unwrap_or_default(),
        )
    };
    let digest_needs = || halterio_proto::hive::digest_needs(&read("DIGEST.md"));
    // The row follows the file within a few seconds.
    let row_matches = |halterio: std::sync::Arc<Halterio>, bug: String, file: Vec<String>| async move {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let row = published(halterio.clone(), bug.clone()).await?;
            if row == file || Instant::now() > deadline {
                println!("row: {row:?}, file: {file:?}");
                return anyhow::Ok(row == file);
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    };

    halterio.queue_message(&bug, DECISION).await?;
    let decided = Instant::now();
    let mut began = false;
    let asked = loop {
        ensure!(
            decided.elapsed() < Duration::from_secs(240),
            "the lead never asked or settled"
        );
        tokio::time::sleep(Duration::from_secs(2)).await;
        match status(halterio.clone(), bug.clone()).await?.as_str() {
            "awaitingInput" => break true,
            "working" => began = true,
            "idle" if began => break false,
            _ => {}
        }
    };
    let needs_while_asking = digest_needs();
    println!(
        "\n=== after {}s, asked with the question tool: {asked}\n{}",
        decided.elapsed().as_secs(),
        read("DIGEST.md")
    );
    let row_while_asking =
        row_matches(halterio.clone(), bug.clone(), needs_while_asking.clone()).await?;

    // The person answers: in the question panel, or as a message.
    if asked {
        let chat = tool_json(
            tools
                .call("get_chat", json!({ "chat": bug }))
                .await
                .map_err(anyhow::Error::msg)?,
        );
        let pending = &chat["pendingInput"];
        println!("question: {pending}");
        let answers: Vec<Value> = pending["questions"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|question| {
                let label = question["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .find(|option| option.to_lowercase().contains("fieldnotes"))
                    .unwrap_or("Fieldnotes");
                json!({ "question_id": question["id"], "labels": [label] })
            })
            .collect();
        tools
            .call(
                "respond_to_input",
                json!({ "chat": bug, "answers": answers }),
            )
            .await
            .map_err(anyhow::Error::msg)?;
    } else {
        halterio.queue_message(&bug, "Fieldnotes.").await?;
    }
    let answered = Instant::now();
    let mut quiet_since: Option<Instant> = None;
    loop {
        ensure!(
            answered.elapsed() < Duration::from_secs(240),
            "the lead never settled after the answer"
        );
        tokio::time::sleep(Duration::from_secs(2)).await;
        if status(halterio.clone(), bug.clone()).await? == "idle" {
            let since = *quiet_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= Duration::from_secs(6) {
                break;
            }
        } else {
            quiet_since = None;
        }
    }
    let needs_after = digest_needs();
    println!(
        "\n=== DIGEST.md after the answer ({}s)\n{}",
        answered.elapsed().as_secs(),
        read("DIGEST.md")
    );
    let row_after = row_matches(halterio.clone(), bug.clone(), needs_after.clone()).await?;
    let about_the_name = |line: &String| {
        let line = line.to_lowercase();
        line.contains("name") || line.contains("fieldnotes") || line.contains("notebook")
    };

    let rules = read("RULES.md").to_lowercase();
    let checks = [
        ("the person's rule is in RULES.md", rules.contains("push")),
        ("two crew sessions", crew.len() >= 2),
        (
            "every brief carries the crew rules",
            briefs_with_rules == crew.len(),
        ),
        (
            "the transcript doesn't show the lead line",
            !lead.to_string().contains("Nobody typed this line"),
        ),
        ("the greeting asks what it is for", greeting.contains('?')),
        ("crew results are kept in reports/", reports.len() >= 2),
        ("the lead wrote its digest", digest_written),
        (
            "the decision is under Needs you",
            needs_while_asking.iter().any(about_the_name),
        ),
        (
            "the digest's Needs you is published in the bug's row",
            row_while_asking && !needs_while_asking.is_empty(),
        ),
        ("the question reached the question panel", asked),
        (
            "the answered item left the digest",
            !needs_after.iter().any(about_the_name),
        ),
        ("and left the bug's row", row_after),
    ];
    let mut failed = 0;
    println!();
    for (what, ok) in checks {
        println!("{} {what}", if ok { "PASS" } else { "FAIL" });
        failed += usize::from(!ok);
    }
    ensure!(failed == 0, "{failed} check(s) failed");
    crew_phase(&halterio, &tools, &bug, &space_id, &device, &work, &model).await
}

/// Whether `chat` is running a turn now.
async fn working(halterio: &Halterio, chat: &str) -> anyhow::Result<bool> {
    Ok(halterio.sessions().await?.iter().any(|session| {
        session.chat_id == chat
            && serde_json::to_value(session.status)
                .ok()
                .is_some_and(|status| status == "working")
    }))
}

/// Wait until none of `chats` has worked for `quiet`, after `pass` holds.
async fn settle(
    halterio: &Halterio,
    chats: &[&str],
    quiet: Duration,
    limit: Duration,
    mut pass: impl FnMut(&[halterio_proto::Chat]) -> bool,
) -> anyhow::Result<()> {
    let started = Instant::now();
    let mut quiet_since: Option<Instant> = None;
    loop {
        ensure!(started.elapsed() < limit, "never settled");
        tokio::time::sleep(Duration::from_secs(2)).await;
        let mut busy = false;
        for chat in chats {
            busy |= working(halterio, chat).await?;
        }
        if busy || !pass(&halterio.chats().await?) {
            quiet_since = None;
            continue;
        }
        if quiet_since.get_or_insert_with(Instant::now).elapsed() >= quiet {
            return Ok(());
        }
    }
}

/// The last finished reply in `chat`.
async fn last_reply(tools: &Tools, chat: &str) -> anyhow::Result<String> {
    let read = tool_json(
        tools
            .call("read_chat", json!({ "chat": chat }))
            .await
            .map_err(anyhow::Error::msg)?,
    );
    Ok(read["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|message| message["role"] == "assistant" && message["status"] == "complete")
        .filter_map(|message| message["text"].as_str())
        .next_back()
        .unwrap_or_default()
        .to_owned())
}

/// H4: hand the lead a session the person started, and one it can't take.
async fn crew_phase(
    halterio: &Halterio,
    tools: &Tools,
    bug: &str,
    space_id: &str,
    device: &str,
    work: &std::path::Path,
    model: &str,
) -> anyhow::Result<()> {
    let config = json!({ "harness": "claude-code", "model": model, "reasoning": null,
        "sandbox": "workspace-write" });
    let lab = work.join(format!("lab-{}", chrono::Utc::now().format("%H%M%S")));
    std::fs::create_dir_all(&lab)?;
    let lab_space = uuid::Uuid::new_v4().to_string();
    halterio
        .mutate(
            json!({ "op": "createSpace", "spaceId": lab_space, "deviceId": device,
            "path": lab.to_string_lossy() }),
        )
        .await?;
    let (footer, elsewhere) = (
        uuid::Uuid::new_v4().to_string(),
        uuid::Uuid::new_v4().to_string(),
    );
    for (chat, space, title) in [
        (&footer, space_id, "Footer notes"),
        (&elsewhere, lab_space.as_str(), "Lab notes"),
    ] {
        halterio
            .mutate(
                json!({ "op": "createChat", "chatId": chat, "spaceId": space, "config": config }),
            )
            .await?;
        halterio
            .mutate(json!({ "op": "renameChat", "chatId": chat, "title": title }))
            .await?;
    }
    // The person's own conversation in it first.
    halterio
        .queue_message(
            &footer,
            "In one line: what is a git tag? Don't touch any files.",
        )
        .await?;
    settle(
        halterio,
        &[&footer],
        Duration::from_secs(5),
        Duration::from_secs(180),
        |_| true,
    )
    .await?;
    println!(
        "\n=== Footer notes, the person's own: {}",
        last_reply(tools, &footer).await?
    );

    let started = Instant::now();
    halterio
        .queue_message(
            bug,
            "Take the session called “Footer notes” into your crew and ask it for a three-line report on what a git branch is. Also take the session called “Lab notes” into your crew; if that doesn't work, tell me why.",
        )
        .await?;
    let parent_of = |chats: &[halterio_proto::Chat], id: &str| {
        chats
            .iter()
            .find(|chat| chat.id == id)
            .and_then(|chat| chat.parent_chat_id.clone())
    };
    let mut adopted = false;
    settle(
        halterio,
        &[bug, &footer],
        Duration::from_secs(20),
        Duration::from_secs(420),
        |chats| {
            adopted |= parent_of(chats, &footer).as_deref() == Some(bug);
            adopted
        },
    )
    .await?;
    println!("adopted and settled after {}s", started.elapsed().as_secs());
    let chats = halterio.chats().await?;
    let footer_read = tool_json(
        tools
            .call("read_chat", json!({ "chat": footer, "limit": 60 }))
            .await
            .map_err(anyhow::Error::msg)?,
    );
    let lead_read = tool_json(
        tools
            .call("read_chat", json!({ "chat": bug, "limit": 60 }))
            .await
            .map_err(anyhow::Error::msg)?,
    );
    let messages = |read: &Value| read["messages"].as_array().cloned().unwrap_or_default();
    // Everything the lead said after it was handed the two sessions.
    let lead_messages = messages(&lead_read);
    let handover = lead_messages
        .iter()
        .rposition(|message| {
            message["role"] == "user"
                && message["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("into your crew"))
        })
        .unwrap_or(0);
    let after_handover: String = lead_messages[handover..]
        .iter()
        .filter(|message| message["role"] == "assistant")
        .filter_map(|message| message["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    println!("\n=== lead after the handover\n{after_handover}");
    let footer_text = footer_read.to_string();
    println!(
        "\n=== Footer notes in the crew\n{}",
        footer_text.chars().take(2500).collect::<String>()
    );
    let in_crew = parent_of(&chats, &footer).as_deref() == Some(bug);
    let lab_alone = parent_of(&chats, &elsewhere).is_none();
    let briefed =
        footer_text.contains("Rules for this crew:") || footer_text.contains("your parent");
    // The tool itself, not the header that names it.
    let reported = messages(&footer_read).iter().any(|message| {
        message["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|tool| tool.to_string().contains("report_result"))
    });
    let explained = {
        let reply = after_handover.to_lowercase();
        reply.contains("lab") && (reply.contains("project") || reply.contains("work"))
    };

    let started = Instant::now();
    halterio
        .queue_message(bug, "Release “Footer notes” from your crew.")
        .await?;
    let mut released = false;
    settle(
        halterio,
        &[bug],
        Duration::from_secs(10),
        Duration::from_secs(240),
        |chats| {
            released |= parent_of(chats, &footer).is_none();
            released
        },
    )
    .await
    .ok();
    println!(
        "\n=== lead after release ({}s)\n{}",
        started.elapsed().as_secs(),
        last_reply(tools, bug).await?
    );

    let checks = [
        ("the lead took “Footer notes” into its crew", in_crew),
        ("its brief came from its lead", briefed),
        ("it reported with report_result", reported),
        ("“Lab notes” stayed out (another project)", lab_alone),
        ("the lead said why “Lab notes” couldn’t join", explained),
        ("released, “Footer notes” is the person’s again", released),
    ];
    let mut failed = 0;
    println!();
    for (what, ok) in checks {
        println!("{} {what}", if ok { "PASS" } else { "FAIL" });
        failed += usize::from(!ok);
    }
    ensure!(failed == 0, "{failed} crew check(s) failed");
    Ok(())
}
