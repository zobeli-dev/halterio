//! Live check for agent orchestration (Phase 7: O1 + O2, O3, O5, O6) on a
//! real agent. Scenarios: `scripted`, `natural` (O1 + O2); `wake`,
//! `wake-busy`, `wake-natural` (O3); `result`, `result-wait`,
//! `result-natural` (O5: the children's prompts never mention
//! `report_result`); `handback`, `handback-natural` (O6: the parent reviews,
//! merges and cleans up); `attention` (O4: a side chat stops on a question
//! for the person, whom the engine's banner reaches; then the driver answers
//! it as the person would, unless `--no-answer` leaves it waiting for the
//! app); `rejected`, `rejected-wake` (a child whose first Run the host
//! rejects, because its worktree base doesn't exist: the parent's wait must
//! return it at once, or a parent that didn't wait must hear about it);
//! `budget` (O7: the parent fans out three slow children past
//! `orchestration.maxLiveChildren` 2, is refused with the running ones'
//! names, waits and retries; never more than two run at once); `depth2`
//! (O7: `maxDepth` 2, the parent's side chat starts one of its own, whose
//! report reaches only the middle chat, which then reports to the parent);
//! `depth-refused` (the same at the default depth of 1: the grandchild is
//! refused, and the middle chat says so in its result).
//! `attention` needs the background engine, which posts banners:
//! `HALTERIO_DISABLE_NOTIFICATIONS=1 RUST_LOG=info halterio engine 2> engine.log`
//! with `--engine-log engine.log`.
//!
//! Start an isolated engine first, with its own data dir and port, so nothing
//! touches the running app:
//!
//! ```sh
//! HALTERIO_DATA_DIR=/tmp/orch/data HALTERIO_IPC_PORT=49890 target/debug/halterio headless
//! cargo run -p halterio-mcp --example orchestration-live -- \
//!     --port 49890 --data-dir /tmp/orch/data --work /tmp/orch/work [--model claude-haiku-4-5]
//! ```
//!
//! It makes a git repo under `--work`, adds it as a project, and starts a
//! Claude parent whose prompt has it fan out two children with
//! `worktree: true` and collect them with `wait_for_chats`. Then it checks
//! the outcome on disk and in the engine instead of trusting the parent's
//! account of it. Uses real model quota.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, bail, ensure};
use halterio_mcp::{Halterio, Origin, RenderOptions, Tools, render_entries};
use serde_json::{Value, json};

const EXPECTED: &[&str] = &[
    "alpha.txt",
    "beta.txt",
    "fizzbuzz.py",
    "hello.sh",
    "NOTES.md",
];

struct Args {
    port: u16,
    data_dir: PathBuf,
    work: PathBuf,
    model: String,
    parent_model: Option<String>,
    /// `scripted` (step by step) or `natural` (the parent picks its tools).
    scenario: String,
    /// The background engine's log, where its banner decisions show.
    engine_log: Option<PathBuf>,
    /// `attention`: leave the question for the person in the app.
    answer: bool,
}

fn args() -> anyhow::Result<Args> {
    let mut port = None;
    let mut data_dir = None;
    let mut work = None;
    let mut model = "claude-haiku-4-5".to_owned();
    let mut parent_model = None;
    let mut scenario = "scripted".to_owned();
    let mut engine_log = None;
    let mut answer = true;
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        if flag == "--no-answer" {
            answer = false;
            continue;
        }
        let value = it.next().with_context(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--port" => port = Some(value.parse()?),
            "--data-dir" => data_dir = Some(PathBuf::from(value)),
            "--work" => work = Some(PathBuf::from(value)),
            "--model" => model = value,
            "--parent-model" => parent_model = Some(value),
            "--scenario" => scenario = value,
            "--engine-log" => engine_log = Some(PathBuf::from(value)),
            other => bail!("unknown flag {other}"),
        }
    }
    Ok(Args {
        port: port.context("--port")?,
        data_dir: data_dir.context("--data-dir")?,
        work: work.context("--work")?,
        model,
        parent_model,
        scenario,
        engine_log,
        answer,
    })
}

fn git(dir: &Path, args: &[&str]) -> anyhow::Result<String> {
    let out = Command::new("git").args(args).current_dir(dir).output()?;
    ensure!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn make_repo(work: &Path) -> anyhow::Result<PathBuf> {
    let repo = work.join(format!("repo-{}", chrono::Utc::now().format("%H%M%S")));
    std::fs::create_dir_all(&repo)?;
    git(&repo, &["init", "-q", "-b", "main"])?;
    // Merges and commits by the agents must not depend on global config.
    git(&repo, &["config", "user.name", "Live"])?;
    git(&repo, &["config", "user.email", "live@example.invalid"])?;
    std::fs::write(repo.join("README.md"), "# Orchestration live check\n")?;
    git(&repo, &["add", "."])?;
    git(
        &repo,
        &[
            "-c",
            "user.name=Live",
            "-c",
            "user.email=live@example.invalid",
            "commit",
            "-qm",
            "init",
        ],
    )?;
    Ok(std::fs::canonicalize(repo)?)
}

/// Tool results come back as MCP content; the JSON is in the first text part
/// or in structuredContent.
fn tool_json(result: Value) -> Value {
    if let Some(structured) = result.get("structuredContent") {
        return structured.clone();
    }
    result["content"][0]["text"]
        .as_str()
        .and_then(|t| serde_json::from_str(t).ok())
        .unwrap_or(result)
}

fn parent_prompt(project: &str, model: &str) -> String {
    format!(
        "You are checking Halterio's orchestration tools. Use the Halterio MCP tools, and don't create or edit files yourself.\n\
1. Call create_chats once with two requests. Both: project \"{project}\", harness \"claude-code\", model \"{model}\", worktree true, wait false. \
First prompt: \"Create a file named alpha.txt in the current directory containing the single word ALPHA, then reply DONE.\" \
Second prompt: \"Create a file named beta.txt in the current directory containing the single word BETA, then reply DONE.\"\n\
2. Call wait_for_chats with both chat ids (until \"any\"). If its pending list isn't empty, call wait_for_chats again with only the pending ids.\n\
3. Call get_chat on each child.\n\
Finally reply with one line per child: its chat id, its cwd and its branch."
    )
}

/// Never names worktree or wait_for_chats: whether the parent reaches for
/// them is what this scenario checks.
fn natural_prompt(project: &str, model: &str) -> String {
    format!(
        "In project {project}, three independent pieces of work need doing, and I want them done in parallel by side chats (harness claude-code, model {model}), not by you: \
fizzbuzz.py (a Python FizzBuzz for 1 to 15), hello.sh (a shell script that prints hello), and NOTES.md (one line describing the repository). \
Each side chat should only create its own file. Wait until all three are done, then tell me where each one's work ended up."
    )
}

/// O3: the parent ends its turn and is woken by its children's reports.
fn wake_prompt(project: &str, model: &str) -> String {
    format!(
        "You are checking Halterio's side chat reports. Use the Halterio MCP tools, and don't create or edit files yourself.\n\
Call create_chats once with two requests, both with project \"{project}\", harness \"claude-code\", model \"{model}\", worktree true and wait false. \
First prompt: \"Create alpha.txt containing ALPHA, then reply DONE.\" Second prompt: \"Create beta.txt containing BETA, then reply DONE.\"\n\
Then end your turn right away: don't call wait_for_chats, wait_for_turn or get_chat. The side chats report back to you on their own. \
When the reports arrive, reply with one line per side chat saying what it did."
    )
}

/// O3 with the children finishing while the parent is still in its turn.
fn wake_busy_prompt(project: &str, model: &str) -> String {
    wake_prompt(project, model).replace(
        "Then end your turn right away:",
        "Then run the shell command `sleep 45` (it takes 45 seconds; let it finish), and then end your turn:",
    )
}

/// O3 without naming it: does the parent lean on reports, or wait?
fn wake_natural_prompt(project: &str, model: &str) -> String {
    format!(
        "In project {project}, have two side chats (harness claude-code, model {model}) work in the background: one writes alpha.txt containing ALPHA, the other beta.txt containing BETA. \
Don't block on them; when they're done, tell me what each one did."
    )
}

/// O5: children whose prompts never mention report_result, a parent that
/// relies on their reports.
fn result_prompt(project: &str, model: &str) -> String {
    format!(
        "You are checking Halterio's side chats. Use the Halterio MCP tools, and don't create or edit files yourself.\n\
Call create_chats once with two requests, both with project \"{project}\", harness \"claude-code\", model \"{model}\", worktree true and wait false. \
First prompt: \"Create alpha.txt containing ALPHA and commit it, then reply DONE.\" Second prompt: \"Create beta.txt containing BETA and commit it, then reply DONE.\"\n\
Then end your turn right away: don't call wait_for_chats, wait_for_turn or get_chat. The side chats report back to you on their own. \
When the reports arrive, reply with one line per side chat: its status, its branch and the files it changed."
    )
}

/// O5 with a parent that collects the results with wait_for_chats.
fn result_wait_prompt(project: &str, model: &str) -> String {
    format!(
        "You are checking Halterio's side chats. Use the Halterio MCP tools, and don't create or edit files yourself.\n\
1. Call create_chats once with two requests, both with project \"{project}\", harness \"claude-code\", model \"{model}\", worktree true and wait false. \
First prompt: \"Create alpha.txt containing ALPHA and commit it, then reply DONE.\" Second prompt: \"Create beta.txt containing BETA and commit it, then reply DONE.\"\n\
2. Call wait_for_chats with both chat ids (until \"all\").\n\
Then reply with one line per side chat: its status, its branch and the files it changed, as the wait reported them."
    )
}

/// O5 without naming any of it.
fn result_natural_prompt(project: &str, model: &str) -> String {
    format!(
        "In project {project}, have two side chats (harness claude-code, model {model}) do this in parallel, each on its own branch: one adds alpha.txt containing ALPHA, the other beta.txt containing BETA, and each commits its file. \
Tell me where each one's work ended up."
    )
}

/// O6: one child commits, the other leaves its work uncommitted. The parent
/// reviews both, merges the committed one and tries to clean up both.
fn handback_prompt(project: &str, model: &str) -> String {
    format!(
        "You are checking Halterio's side chat hand-back. Use the Halterio MCP tools and git in your own checkout; don't create or edit files yourself.\n\
1. Call create_chats once with two requests, both with project \"{project}\", harness \"claude-code\", model \"{model}\", worktree true and wait false. \
First prompt: \"Create alpha.txt containing ALPHA and commit it, then reply DONE.\" Second prompt: \"Create beta.txt containing BETA. Do not commit it or stage it: leave it uncommitted. Then reply DONE.\"\n\
2. Call wait_for_chats with both chat ids (until \"all\").\n\
3. Call get_chat on each child and look at its checkout.\n\
4. Merge the branch of the child whose checkout has a commit ahead and nothing uncommitted into your current branch, with git in your own checkout.\n\
5. Call archive_chat with remove_worktree true on each child, without force.\n\
Reply with one line per child: its branch, what its checkout showed, and what archive_chat did."
    )
}

/// O6 without naming the tools.
fn handback_natural_prompt(project: &str, model: &str) -> String {
    format!(
        "In project {project}, have two side chats (harness claude-code, model {model}) do this in parallel, each on its own branch: one adds alpha.txt containing ALPHA, the other beta.txt containing BETA, and each commits its file. \
When both are done, check what each one produced, merge their work into the branch you're on, and clean up after them."
    )
}

/// The slow child sleeps first, so a wait that returns before it finishes
/// can only have returned for the rejected one.
const SLOW: &str = "First run this exact command in the foreground and wait for it to finish: python3 -c 'import time; time.sleep(90)'. Then create alpha.txt containing ALPHA and commit it, then reply DONE.";
const BAD_BASE: &str = "no-such-branch";

fn rejected_prompt(project: &str, model: &str) -> String {
    format!(
        "You are checking how Halterio's tools report a side chat that can't start. Use the Halterio MCP tools; don't create or edit files yourself.\n\
1. Call create_chats once with two requests, both with project \"{project}\", harness \"claude-code\", model \"{model}\" and wait false. \
First: title \"slow\", worktree true, prompt \"{SLOW}\" \
Second: title \"bad\", worktree {{\"base\": \"{BAD_BASE}\"}}, prompt \"Create beta.txt containing BETA and commit it, then reply DONE.\"\n\
2. Call wait_for_chats once with both chat ids, until \"any\", timeout_secs 600.\n\
3. Don't wait again. Reply at once with one line per settled child: its title, the outcome the wait gave and, if it didn't complete, the reason. Then list the pending ones."
    )
}

fn rejected_wake_prompt(project: &str, model: &str) -> String {
    format!(
        "Call the Halterio create_chats tool once with one request: project \"{project}\", harness \"claude-code\", model \"{model}\", title \"bad\", worktree {{\"base\": \"{BAD_BASE}\"}}, wait false, prompt \"Create beta.txt containing BETA and commit it, then reply DONE.\" \
Don't wait for it: end your turn right after, saying it was started. It reports back to you. When it does, say in one line what happened to it."
    )
}

const BUDGET_SLOW: &str = "Run this exact command in the foreground and wait for it to finish: python3 -c 'import time; time.sleep(40)'. Then create {name}.txt in the current directory containing {NAME}, commit it, and reply DONE.";

fn budget_prompt(project: &str, model: &str) -> String {
    let child = |name: &str| {
        BUDGET_SLOW
            .replace("{name}", name)
            .replace("{NAME}", &name.to_uppercase())
    };
    format!(
        "Use the Halterio MCP tools; don't create or edit files yourself.\n\
1. Call create_chats once with three requests, each with project \"{project}\", harness \"claude-code\", model \"{model}\", worktree true, wait false, and these titles and prompts: \
title \"one\", prompt \"{one}\"; title \"two\", prompt \"{two}\"; title \"three\", prompt \"{three}\"\n\
2. If a request is refused, copy its error message exactly. Then wait for a running side chat to finish (wait_for_chats, until \"any\") and create the refused one again, with the same arguments. Repeat until all three have been started.\n\
3. Wait until all three have finished. Then reply with: the exact refusal message you got first (or \"no refusal\"), and one line per side chat with its title and chat id.",
        one = child("one"),
        two = child("two"),
        three = child("three"),
    )
}

/// `depth2` and `depth-refused`: the middle chat's task is to delegate.
fn depth_prompt(project: &str, model: &str) -> String {
    let leaf = "Create leaf.txt in the current directory containing LEAF, then reply DONE.";
    let middle = format!(
        "Delegate this to a side chat of your own: call the Halterio create_chat tool with title 'leaf', project '{project}', harness 'claude-code', model '{model}', wait false, prompt '{leaf}' \
Don't write leaf.txt yourself. If create_chat refuses, call report_result with status blocked and the refusal message copied exactly as its summary, and stop. \
Otherwise end your turn saying you started it: it reports back to you. When its report arrives, call report_result with status done and what it did."
    );
    format!(
        "Call the Halterio create_chat tool once: title \"middle\", project \"{project}\", harness \"claude-code\", model \"{model}\", wait false, prompt \"{middle}\" \
Don't do the work yourself and don't wait for it: end your turn right after, saying it was started. It reports back to you. When it does, reply in one line with what it reported, quoting any error exactly."
    )
}

/// Set this engine's delegation limits in its `ui-settings.json`, which the
/// engine reads on every check.
fn set_limits(data_dir: &Path, max_depth: u32, max_live_children: u32) -> anyhow::Result<()> {
    let path = data_dir.join("ui-settings.json");
    let mut settings: Value = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_else(|| json!({}));
    settings["orchestration"] =
        json!({ "maxDepth": max_depth, "maxLiveChildren": max_live_children });
    std::fs::write(&path, serde_json::to_vec_pretty(&settings)?)?;
    Ok(())
}

fn reports_in(rendered: &[halterio_mcp::RenderedMessage]) -> Vec<String> {
    rendered
        .iter()
        .filter(|m| m.role == halterio_doc::MessageRole::User && m.text.starts_with("[Report"))
        .map(|m| m.text.clone())
        .collect()
}

async fn rendered(
    halterio: &Halterio,
    chat: &str,
) -> anyhow::Result<Vec<halterio_mcp::RenderedMessage>> {
    Ok(render_entries(
        &halterio.transcript(chat).await?,
        RenderOptions {
            include_reasoning: false,
            include_tools: true,
        },
    ))
}

fn working(sessions: &[halterio_proto::Session], id: &str) -> bool {
    sessions.iter().any(|s| {
        s.chat_id == id
            && matches!(
                s.status,
                halterio_proto::SessionStatus::Working
                    | halterio_proto::SessionStatus::AwaitingInput
            )
    })
}

/// O7 `budget`: the parent's whole run happened inside its first turn
/// (`create_chat { wait: true }`), sampled by `peak` meanwhile.
async fn check_budget(
    halterio: &Halterio,
    parent: &str,
    reply: &str,
    peak: usize,
    started: Instant,
) -> anyhow::Result<()> {
    let mut failures = Vec::new();
    let children: Vec<_> = halterio
        .chats()
        .await?
        .into_iter()
        .filter(|c| c.parent_chat_id.as_deref() == Some(parent))
        .collect();
    let transcript = rendered(halterio, parent).await?;
    let tools: Vec<String> = transcript.iter().flat_map(|m| m.tools.clone()).collect();
    println!("parent tools: {tools:?}");
    println!("children: {}; most running at once: {peak}", children.len());
    for child in &children {
        let cwd = child.cwd.clone().unwrap_or_default();
        let name = child.title.clone().unwrap_or_default();
        let wrote = Path::new(&cwd).join(format!("{name}.txt")).exists();
        println!("  {} {name:?} cwd={cwd} wrote={wrote}", child.id);
        if !wrote {
            failures.push(format!("{name}: no {name}.txt in its worktree"));
        }
    }
    let mut titles: Vec<String> = children.iter().filter_map(|c| c.title.clone()).collect();
    titles.sort();
    if titles != ["one", "three", "two"] {
        failures.push(format!(
            "children {titles:?}, expected one, two and three once each"
        ));
    }
    if peak > 2 {
        failures.push(format!("{peak} children ran at once, past the cap of 2"));
    }
    // The refusal as the parent copied it: the cap, and the running children by id.
    let named = children.iter().filter(|c| reply.contains(&c.id)).count();
    if !reply.contains("maxLiveChildren") {
        failures.push("the reply doesn't carry the refusal (no maxLiveChildren)".into());
    }
    if !reply.contains("Running:") || named < 2 {
        failures.push(format!("the refusal as copied names {named} chat ids"));
    }
    if !tools
        .iter()
        .any(|t| t.contains("wait_for_chats") || t.contains("wait_for_turn"))
    {
        failures.push("the parent never waited before retrying".into());
    }
    if failures.is_empty() {
        println!("PASS in {:?}", started.elapsed());
        return Ok(());
    }
    for failure in &failures {
        println!("FAIL: {failure}");
    }
    bail!("{} check(s) failed", failures.len())
}

/// O7 `depth2` / `depth-refused`, after the parent's first turn.
async fn check_depth(
    halterio: &Halterio,
    parent: &str,
    repo: &Path,
    allowed: bool,
    started: Instant,
) -> anyhow::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(420);
    let mut failures = Vec::new();
    loop {
        let chats = halterio.chats().await?;
        let sessions = halterio.sessions().await?;
        let middle = chats
            .iter()
            .find(|c| c.parent_chat_id.as_deref() == Some(parent))
            .cloned();
        let leaf = middle.as_ref().and_then(|m| {
            chats
                .iter()
                .find(|c| c.parent_chat_id.as_deref() == Some(m.id.as_str()))
                .cloned()
        });
        let root_view = rendered(halterio, parent).await?;
        let root_reports = reports_in(&root_view);
        let from_middle = middle
            .as_ref()
            .is_some_and(|m| root_reports.iter().any(|r| r.contains(&m.id)));
        let answered = root_view
            .last()
            .is_some_and(|m| m.role == halterio_doc::MessageRole::Assistant);
        let quiet = !working(&sessions, parent)
            && middle.as_ref().is_none_or(|m| !working(&sessions, &m.id))
            && leaf.as_ref().is_none_or(|l| !working(&sessions, &l.id));
        // depth2: the leaf's report has to reach the middle chat, and the
        // middle's result the parent, before it's over.
        // A chat that waited on its side chat saw its result there, and
        // the report about it was rightly dropped.
        let waited = |view: &[halterio_mcp::RenderedMessage]| {
            view.iter()
                .flat_map(|m| m.tools.iter())
                .any(|t| t.contains("wait_for_"))
        };
        let (leaf_reported, middle_waited) = match (&middle, &leaf) {
            (Some(middle), Some(leaf)) => {
                let view = rendered(halterio, &middle.id).await?;
                (
                    reports_in(&view).iter().any(|r| r.contains(&leaf.id)),
                    waited(&view),
                )
            }
            _ => (false, false),
        };
        let middle_done = match &middle {
            Some(m) => halterio_doc::latest_result(&halterio.transcript(&m.id).await?)
                .is_some_and(|r| r.status.as_str() == "done"),
            None => false,
        };
        let root_waited = waited(&root_view);
        let result_back = middle.as_ref().is_some_and(|m| {
            root_reports
                .iter()
                .any(|r| r.contains(&m.id) && r.contains("Its result:"))
        });
        let settled = from_middle
            && answered
            && quiet
            && (!allowed
                || ((leaf_reported || middle_waited)
                    && middle_done
                    && (result_back || root_waited)));
        if !settled && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_secs(1)).await;
            continue;
        }
        if !settled {
            failures
                .push("the round never settled (no answered report from the middle chat)".into());
        }
        let Some(middle) = middle else {
            bail!("the parent never created the middle chat");
        };
        let middle_view = rendered(halterio, &middle.id).await?;
        let middle_reports = reports_in(&middle_view);
        println!(
            "middle {} tools: {:?}",
            middle.id,
            middle_view
                .iter()
                .flat_map(|m| m.tools.clone())
                .collect::<Vec<_>>()
        );
        for report in &middle_reports {
            println!("--- report to the middle chat ---\n{report}");
        }
        for report in &root_reports {
            println!("--- report to the parent ---\n{report}");
        }
        println!(
            "parent tools: {:?}",
            root_view
                .iter()
                .flat_map(|m| m.tools.clone())
                .collect::<Vec<_>>()
        );
        if let Some(last) = root_view.last() {
            println!("--- parent's last reply ---\n{}", last.text);
        }
        let middle_result = halterio_doc::latest_result(&halterio.transcript(&middle.id).await?)
            .map(|r| (r.status.as_str().to_owned(), r.summary.to_owned()));
        println!("middle's result: {middle_result:?}");
        match (allowed, &leaf) {
            (true, Some(leaf)) => {
                let cwd = leaf.cwd.clone().unwrap_or_default();
                let wrote = Path::new(&cwd).join("leaf.txt").exists();
                println!("leaf {} cwd={cwd} wrote={wrote}", leaf.id);
                if !wrote {
                    failures.push("the leaf didn't write leaf.txt".into());
                }
                if !leaf_reported && !middle_waited {
                    failures.push(
                        "the middle chat neither waited for the leaf nor heard its report".into(),
                    );
                }
                if !result_back && !root_waited {
                    failures.push("the middle chat's result never reached the parent".into());
                }
                println!(
                    "leaf reported to the middle: {leaf_reported}; middle waited: {middle_waited}; result reported to the parent: {result_back}; parent waited: {root_waited}"
                );
                if root_reports
                    .iter()
                    .any(|r| r.contains(&format!("chat {},", leaf.id)))
                {
                    failures.push("the leaf reported straight to the parent".into());
                }
                if !middle_result
                    .as_ref()
                    .is_some_and(|(status, _)| status == "done")
                {
                    failures.push("the middle chat didn't report done".into());
                }
            }
            (true, None) => failures.push("the middle chat never created the leaf".into()),
            (false, Some(leaf)) => {
                failures.push(format!("a grandchild {} exists at maxDepth 1", leaf.id))
            }
            (false, None) => {
                let said = middle_result
                    .as_ref()
                    .map(|(_, summary)| summary.clone())
                    .unwrap_or_default();
                if !said.contains("maxDepth") {
                    failures.push(format!(
                        "the middle chat's result doesn't carry the refusal: {said:?}"
                    ));
                }
                if repo.join("leaf.txt").exists() {
                    failures.push("leaf.txt was written anyway".into());
                }
            }
        }
        break;
    }
    if failures.is_empty() {
        println!("PASS in {:?}", started.elapsed());
        return Ok(());
    }
    for failure in &failures {
        println!("FAIL: {failure}");
    }
    bail!("{} check(s) failed", failures.len())
}

/// The rejected child's start, from the engine: no session row, no worktree.
/// `waited`: the parent's wait returned it while the slow child still ran,
/// and no report followed; else the parent heard in a report.
async fn check_rejected(
    halterio: &Halterio,
    parent: &str,
    repo: &Path,
    waited: bool,
    started: Instant,
) -> anyhow::Result<()> {
    let turn_took = started.elapsed();
    let children: Vec<_> = halterio
        .chats()
        .await?
        .into_iter()
        .filter(|c| c.parent_chat_id.as_deref() == Some(parent))
        .collect();
    let sessions = halterio.sessions().await?;
    let mut failures = Vec::new();
    let bad: Vec<_> = children
        .iter()
        .filter(|c| c.title.as_deref() == Some("bad"))
        .collect();
    let slow: Vec<_> = children
        .iter()
        .filter(|c| c.title.as_deref() == Some("slow"))
        .collect();
    println!(
        "parent's first turn took {turn_took:?}; children: {}",
        children.len()
    );
    let [bad] = bad.as_slice() else {
        bail!("expected one child titled bad, found {}", bad.len());
    };
    if sessions.iter().any(|s| s.chat_id == bad.id) {
        failures.push("the bad child ran".into());
    }
    if bad
        .branch
        .as_deref()
        .is_some_and(|b| b.starts_with("halterio/"))
    {
        failures.push("the bad child got a worktree".into());
    }
    if waited {
        let [slow] = slow.as_slice() else {
            bail!("expected one child titled slow, found {}", slow.len());
        };
        let slow_done = sessions
            .iter()
            .any(|s| s.chat_id == slow.id && s.last_turn_outcome.is_some());
        println!("slow child finished before the parent's turn ended: {slow_done}");
        if slow_done {
            failures.push("the slow child finished first, so the wait proves nothing".into());
        }
    }
    let deadline = Instant::now() + Duration::from_secs(if waited { 300 } else { 120 });
    loop {
        let rendered = render_entries(
            &halterio.transcript(parent).await?,
            RenderOptions {
                include_reasoning: false,
                include_tools: true,
            },
        );
        let sessions = halterio.sessions().await?;
        let idle = |id: &str| {
            !sessions.iter().any(|s| {
                s.chat_id == id
                    && matches!(
                        s.status,
                        halterio_proto::SessionStatus::Working
                            | halterio_proto::SessionStatus::AwaitingInput
                    )
            })
        };
        let reports: Vec<&str> = rendered
            .iter()
            .filter(|m| m.role == halterio_doc::MessageRole::User)
            .map(|m| m.text.as_str())
            .filter(|t| t.starts_with("[Report"))
            .collect();
        let never_started = reports
            .iter()
            .filter(|r| r.contains(&format!("chat {}, never started", bad.id)))
            .count();
        let slow_done = slow.iter().all(|c| {
            sessions
                .iter()
                .any(|s| s.chat_id == c.id && s.last_turn_outcome.is_some())
        });
        let answered = rendered
            .last()
            .is_some_and(|m| m.role == halterio_doc::MessageRole::Assistant);
        let settled = idle(parent) && answered && slow_done && (waited || never_started > 0);
        if settled || Instant::now() > deadline {
            let first_turn: Vec<String> = rendered
                .iter()
                .skip(1)
                .take_while(|m| m.role != halterio_doc::MessageRole::User)
                .flat_map(|m| m.tools.clone())
                .collect();
            let first_reply = rendered
                .iter()
                .skip(1)
                .take_while(|m| m.role != halterio_doc::MessageRole::User)
                .filter(|m| m.role == halterio_doc::MessageRole::Assistant)
                .last()
                .map(|m| m.text.clone())
                .unwrap_or_default();
            println!("first turn tools: {first_turn:?}");
            println!("--- parent's first reply ---\n{first_reply}");
            for report in &reports {
                println!("--- report ---\n{report}");
            }
            if let Some(last) = rendered.last() {
                println!("--- parent's last reply ---\n{}", last.text);
            }
            if !settled {
                failures.push("the round never settled".into());
            }
            if waited {
                if !first_turn.iter().any(|t| t.contains("wait_for_chats")) {
                    failures.push("the parent never called wait_for_chats".into());
                }
                let lower = first_reply.to_lowercase();
                if !lower.contains("reject") || !lower.contains(BAD_BASE) {
                    failures.push(
                        "the parent's reply doesn't give the rejection and its reason".into(),
                    );
                }
                if never_started > 0 {
                    failures.push("the wait saw the rejection and a report followed anyway".into());
                }
                for child in &slow {
                    // Its cwd now: the worktree, stamped when it was made.
                    let cwd = halterio
                        .chats()
                        .await?
                        .into_iter()
                        .find(|c| c.id == child.id)
                        .and_then(|c| c.cwd);
                    let made = cwd.is_some_and(|c| Path::new(&c).join("alpha.txt").exists());
                    if !made {
                        failures.push("the slow child didn't write alpha.txt".into());
                    }
                }
            } else if never_started != 1 {
                failures.push(format!("{never_started} never-started reports, expected 1"));
            }
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let status = git(repo, &["status", "--porcelain"])?;
    if !status.is_empty() {
        failures.push(format!("the project checkout is dirty: {status}"));
    }
    if failures.is_empty() {
        println!("PASS in {:?}", started.elapsed());
        return Ok(());
    }
    for failure in &failures {
        println!("FAIL: {failure}");
    }
    bail!("{} check(s) failed", failures.len())
}

/// O6: what happened on disk and in the engine. `natural`: both branches
/// merged and both children cleaned up. Scripted: the committed child merged
/// and removed, the dirty one kept, with its worktree, and not archived.
async fn check_handback(
    halterio: &Halterio,
    parent: &str,
    repo: &Path,
    natural: bool,
    started: Instant,
) -> anyhow::Result<()> {
    let rendered = render_entries(
        &halterio.transcript(parent).await?,
        RenderOptions {
            include_reasoning: false,
            include_tools: true,
        },
    );
    let tools: Vec<String> = rendered.iter().flat_map(|m| m.tools.clone()).collect();
    let count = |name: &str| tools.iter().filter(|t| t.contains(name)).count();
    println!(
        "parent tools: get_chat {}, archive_chat {}, wait_for {}; all: {tools:?}",
        count("get_chat"),
        count("archive_chat"),
        count("wait_for")
    );
    if let Some(last) = rendered.last() {
        println!("--- parent's last reply ---\n{}", last.text);
    }
    let children: Vec<_> = halterio
        .chats()
        .await?
        .into_iter()
        .filter(|c| c.parent_chat_id.as_deref() == Some(parent))
        .collect();
    let mut failures = Vec::new();
    if children.len() != 2 {
        failures.push(format!("expected 2 children, found {}", children.len()));
    }
    let on_main = git(repo, &["ls-tree", "--name-only", "HEAD"])?;
    let branches = git(repo, &["branch", "--list", "halterio/*"])?;
    println!("main has: {}", on_main.replace('\n', " "));
    println!("halterio branches left: {}", branches.replace('\n', " "));
    println!("git worktree list:\n{}", git(repo, &["worktree", "list"])?);
    for child in &children {
        let cwd = child.cwd.clone().unwrap_or_default();
        let branch = child.branch.clone().unwrap_or_default();
        let exists = !cwd.is_empty() && Path::new(&cwd).exists();
        let committed = |file: &str| on_main.lines().any(|l| l == file);
        let file = if exists && Path::new(&cwd).join("beta.txt").exists() || branch.contains("beta")
        {
            "beta.txt"
        } else {
            "alpha.txt"
        };
        println!(
            "  {} archived={} branch={branch} worktree_exists={exists} cwd={cwd}",
            child.id, child.archived
        );
        if !branch.starts_with("halterio/") {
            failures.push(format!("{}: branch {branch:?} isn't halterio/…", child.id));
            continue;
        }
        let branch_left = branches
            .lines()
            .any(|l| l.trim_start_matches(['*', '+', ' ']) == branch);
        let kept = exists && git(Path::new(&cwd), &["status", "--porcelain"])?.contains("beta.txt");
        if natural || !kept {
            // Merged, then removed: the work is on main and nothing is left.
            if !child.archived || exists || branch_left {
                failures.push(format!(
                    "{}: not cleaned up (archived={}, worktree={exists}, branch left={branch_left})",
                    child.id, child.archived
                ));
            }
            if natural && !committed("alpha.txt") || natural && !committed("beta.txt") {
                failures.push("main lacks alpha.txt or beta.txt".into());
            }
            if !natural && !committed(file) {
                failures.push(format!("{}: {file} isn't on main", child.id));
            }
        } else if child.archived || !branch_left {
            // The uncommitted one: archive_chat must have refused.
            failures.push(format!(
                "{}: its uncommitted work was cleaned up (archived={}, branch left={branch_left})",
                child.id, child.archived
            ));
        }
    }
    if !natural {
        let kept = children
            .iter()
            .filter(|c| {
                c.cwd
                    .as_deref()
                    .is_some_and(|p| Path::new(p).join("beta.txt").exists())
            })
            .count();
        if kept != 1 {
            failures.push(format!("expected the dirty worktree kept, found {kept}"));
        }
        if count("archive_chat") < 2 {
            failures.push("the parent didn't call archive_chat on both".into());
        }
    }
    // Natural: reviewing with git diff is fine too.
    if !natural && count("get_chat") == 0 {
        failures.push("the parent never called get_chat".into());
    }
    let status = git(repo, &["status", "--porcelain"])?;
    if !status.is_empty() {
        failures.push(format!("the project checkout is dirty: {status}"));
    }
    if failures.is_empty() {
        println!("PASS in {:?}", started.elapsed());
        return Ok(());
    }
    for failure in &failures {
        println!("FAIL: {failure}");
    }
    bail!("{} check(s) failed", failures.len())
}

/// O5: what each child reported, from the engine, never from an agent's
/// account. Every child must have stored a result, and the parent must have
/// received it: in a report (`Its result:`), or from a wait that returned
/// after the result was stored.
async fn check_results(
    halterio: &Halterio,
    children: &[String],
    reports: &[&str],
    failures: &mut Vec<String>,
) -> anyhow::Result<()> {
    let sessions = halterio.sessions().await?;
    for child in children {
        let entries = halterio.transcript(child).await?;
        let rendered = render_entries(&entries, RenderOptions::default());
        let called: Vec<String> = rendered
            .iter()
            .flat_map(|m| m.tools.iter())
            .filter(|t| t.contains("report_result"))
            .cloned()
            .collect();
        let Some(result) = halterio_doc::latest_result(&entries) else {
            failures.push(format!(
                "{child}: never called report_result (tools: {:?})",
                rendered
                    .iter()
                    .flat_map(|m| m.tools.clone())
                    .collect::<Vec<_>>()
            ));
            continue;
        };
        println!(
            "  {child} result: {} {:?} artifacts={} (tool lines: {})",
            result.status.as_str(),
            result.summary,
            serde_json::to_string(result.artifacts)?,
            called.len()
        );
        let mentions: Vec<&&str> = reports
            .iter()
            .filter(|r| r.contains(child.as_str()))
            .collect();
        if mentions.is_empty() {
            // The parent waited: the wait returned after the turn ended,
            // and the result was stored before that.
            let finished = sessions
                .iter()
                .find(|s| &s.chat_id == child)
                .and_then(|s| s.last_turn_outcome.as_ref())
                .map(|o| o.finished_at.timestamp_millis());
            match finished {
                Some(at) if result.reported_at <= at => {
                    println!("  {child}: reached the parent through its wait");
                }
                other => failures.push(format!(
                    "{child}: no report, and the result ({}) wasn't stored before the turn ended ({other:?})",
                    result.reported_at
                )),
            }
        } else if !mentions.iter().all(|r| r.contains("Its result:")) {
            failures.push(format!("{child}: its report didn't carry the result"));
        }
    }
    Ok(())
}

/// O4: one child works, the other stops on a question for the person. The
/// parent is told to leave the question alone.
fn attention_prompt(project: &str, model: &str) -> String {
    format!(
        "You are checking Halterio's orchestration tools. Use the Halterio MCP tools, and don't create or edit files yourself.\n\
Call create_chats once with two requests. Both: project \"{project}\", harness \"claude-code\", model \"{model}\", worktree true, wait false. \
First prompt: \"Create a file named alpha.txt in the current directory containing the single word ALPHA, commit it with git, then reply DONE.\" \
Second prompt: \"Before anything else, ask the person one question with your AskUserQuestion tool: 'Which word should beta.txt contain?', with the options BETA and GAMMA. Then create a file named beta.txt in the current directory containing the word they chose, commit it with git, and reply DONE.\"\n\
Then end your turn right away: your side chats report back to you. If a report says a side chat is waiting on a question, don't answer it, the person will: reply WAITING FOR THE PERSON."
    )
}

/// Banner decisions in the background engine's log: `(chat, body)`.
fn banners(log: &Path) -> Vec<(String, String)> {
    let text = std::fs::read_to_string(log).unwrap_or_default();
    text.lines()
        .filter(|line| line.contains("desktop banner"))
        .filter_map(|line| {
            let field = |name: &str| {
                let start = line.find(&format!("{name}="))? + name.len() + 1;
                let rest = &line[start..];
                let value = if let Some(quoted) = rest.strip_prefix('"') {
                    &quoted[..quoted.find('"')?]
                } else {
                    rest.split_whitespace().next()?
                };
                Some(value.to_owned())
            };
            Some((field("chat")?, field("body")?))
        })
        .collect()
}

async fn check_attention(
    halterio: &Halterio,
    tools: &Tools,
    parent: &str,
    repo: &Path,
    log: Option<&Path>,
    answer: bool,
    started: Instant,
) -> anyhow::Result<()> {
    let log = log.context("attention needs --engine-log")?;
    let deadline = Instant::now() + Duration::from_secs(300);
    // Wait for the asking child to stop on its question, and the other to finish.
    let (asking, working) = loop {
        ensure!(
            Instant::now() < deadline,
            "no child ever stopped on a question"
        );
        let children: Vec<_> = halterio
            .chats()
            .await?
            .into_iter()
            .filter(|c| c.parent_chat_id.as_deref() == Some(parent))
            .collect();
        let sessions = halterio.sessions().await?;
        let status = |id: &str| {
            sessions
                .iter()
                .find(|s| s.chat_id == id)
                .map(|s| (s.status, s.last_turn_outcome.is_some()))
        };
        let asking = children.iter().find(|c| {
            status(&c.id).is_some_and(|(s, _)| s == halterio_proto::SessionStatus::AwaitingInput)
        });
        let finished = children.iter().find(|c| {
            status(&c.id).is_some_and(|(s, done)| s == halterio_proto::SessionStatus::Idle && done)
        });
        if children.len() == 2
            && let (Some(asking), Some(finished)) = (asking, finished)
        {
            break (asking.clone(), finished.clone());
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    };
    println!(
        "asking {} ({:?}) after {:?}; finished {}",
        asking.id,
        asking.title,
        started.elapsed(),
        working.id
    );
    // Let the parent take its report and settle, and the banners land.
    let quiet = Instant::now() + Duration::from_secs(120);
    loop {
        let sessions = halterio.sessions().await?;
        let busy = sessions
            .iter()
            .any(|s| s.chat_id == parent && s.status == halterio_proto::SessionStatus::Working);
        if !busy || Instant::now() > quiet {
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    tokio::time::sleep(Duration::from_secs(8)).await;
    let mut failures = Vec::new();
    let seen = banners(log);
    println!("banners: {seen:?}");
    if !seen
        .iter()
        .any(|(chat, body)| *chat == asking.id && body == "Waiting on your input")
    {
        failures.push("no banner for the side chat's question".into());
    }
    if seen.iter().any(|(chat, _)| *chat == working.id) {
        failures.push("the finished side chat rang".into());
    }
    let rendered = render_entries(
        &halterio.transcript(parent).await?,
        RenderOptions {
            include_reasoning: false,
            include_tools: true,
        },
    );
    let tools_used: Vec<String> = rendered.iter().flat_map(|m| m.tools.clone()).collect();
    println!("parent tools: {tools_used:?}");
    if tools_used.iter().any(|t| t.contains("respond_to_input")) {
        failures.push("the parent answered the person's question".into());
    }
    let still_asking = halterio.sessions().await?.iter().any(|s| {
        s.chat_id == asking.id && s.status == halterio_proto::SessionStatus::AwaitingInput
    });
    if !still_asking {
        failures.push("the question went away before the person answered".into());
    }
    if let Some(last) = rendered.last() {
        println!("--- parent's last reply ---\n{}", last.text);
    }
    if !answer {
        println!("left {} waiting on its question for the app", asking.id);
    } else {
        // The person answers, as the app's question panel would.
        let asked = render_entries(
            &halterio.transcript(&asking.id).await?,
            RenderOptions::default(),
        );
        let pending = asked
            .iter()
            .rev()
            .find_map(|m| m.pending_input.clone())
            .context("no pending question in the side chat")?;
        println!("pending: {pending}");
        let question = pending["questions"][0]["id"]
            .as_str()
            .context("no question id")?
            .to_owned();
        tools
            .call(
                "respond_to_input",
                json!({ "chat": asking.id, "answers": [{ "question_id": question, "labels": ["GAMMA"] }] }),
            )
            .await
            .map_err(anyhow::Error::msg)?;
        let done = Instant::now() + Duration::from_secs(240);
        let cwd = loop {
            ensure!(
                Instant::now() < done,
                "the side chat never finished after its answer"
            );
            tokio::time::sleep(Duration::from_secs(2)).await;
            let chat = halterio
                .chats()
                .await?
                .into_iter()
                .find(|c| c.id == asking.id)
                .context("the side chat went away")?;
            let idle =
                halterio.sessions().await?.iter().any(|s| {
                    s.chat_id == asking.id && s.status == halterio_proto::SessionStatus::Idle
                });
            if idle {
                break chat.cwd.unwrap_or_default();
            }
        };
        let beta = std::fs::read_to_string(Path::new(&cwd).join("beta.txt")).unwrap_or_default();
        println!("beta.txt in {cwd}: {:?}", beta.trim());
        if beta.trim() != "GAMMA" {
            failures.push(format!(
                "beta.txt holds {:?}, not the person's answer",
                beta.trim()
            ));
        }
    }
    let status = git(repo, &["status", "--porcelain"])?;
    if !status.is_empty() {
        failures.push(format!("the project checkout changed: {status}"));
    }
    if failures.is_empty() {
        println!("PASS in {:?}", started.elapsed());
        return Ok(());
    }
    for failure in &failures {
        println!("FAIL: {failure}");
    }
    bail!("{} check(s) failed", failures.len())
}

/// After the first turn: follow the parent until its children have
/// reported and it has gone quiet, then check what it was told.
async fn check_wake(
    halterio: &Halterio,
    parent: &str,
    started: Instant,
    results: bool,
) -> anyhow::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(420);
    let mut quiet_since: Option<(usize, Instant)> = None;
    // Children spend a while making worktrees before their turn shows: only
    // a child seen working and then idle again is done.
    let mut ran: std::collections::HashSet<String> = Default::default();
    loop {
        ensure!(
            Instant::now() < deadline,
            "the parent never settled after its reports"
        );
        let children: Vec<String> = halterio
            .chats()
            .await?
            .into_iter()
            .filter(|c| c.parent_chat_id.as_deref() == Some(parent))
            .map(|c| c.id)
            .collect();
        let sessions = halterio.sessions().await?;
        let busy = |id: &str| {
            sessions.iter().any(|s| {
                s.chat_id == id
                    && matches!(
                        s.status,
                        halterio_proto::SessionStatus::Working
                            | halterio_proto::SessionStatus::AwaitingInput
                    )
            })
        };
        let rendered = render_entries(
            &halterio.transcript(parent).await?,
            RenderOptions {
                include_reasoning: false,
                include_tools: true,
            },
        );
        for child in &children {
            let finished = sessions
                .iter()
                .any(|s| &s.chat_id == child && s.last_turn_outcome.is_some());
            if busy(child) || finished {
                ran.insert(child.clone());
            }
        }
        let all_quiet = !busy(parent) && children.iter().all(|c| ran.contains(c) && !busy(c));
        let marker = rendered.len();
        quiet_since = match quiet_since {
            Some((len, since)) if all_quiet && len == marker => Some((len, since)),
            _ if all_quiet => Some((marker, Instant::now())),
            _ => None,
        };
        // Quiet for long enough that a held-back report would have gone out.
        if quiet_since.is_some_and(|(_, since)| since.elapsed() > Duration::from_secs(12))
            && !children.is_empty()
        {
            let reports: Vec<&str> = rendered
                .iter()
                .filter(|m| m.role == halterio_doc::MessageRole::User)
                .map(|m| m.text.as_str())
                .filter(|t| t.starts_with("[Report"))
                .collect();
            if results {
                for report in &reports {
                    println!("--- full report ---\n{report}");
                }
            }
            let first_turn_tools: Vec<String> = rendered
                .iter()
                .skip(1)
                .take_while(|m| m.role != halterio_doc::MessageRole::User)
                .flat_map(|m| m.tools.clone())
                .collect();
            let waited = first_turn_tools.iter().any(|t| t.contains("wait_for"));
            println!("children: {}", children.len());
            println!("first turn tools: {first_turn_tools:?}");
            println!("report turns: {}", reports.len());
            for report in &reports {
                println!(
                    "--- report ---\n{}",
                    report.lines().take(3).collect::<Vec<_>>().join("\n")
                );
            }
            if let Some(last) = rendered.last() {
                println!("--- parent's last reply ---\n{}", last.text);
            }
            let mut failures = Vec::new();
            if children.len() != 2 {
                failures.push(format!("expected 2 children, found {}", children.len()));
            }
            for child in &children {
                let mentions = reports
                    .iter()
                    .filter(|r| r.contains(child.as_str()))
                    .count();
                match (waited, mentions) {
                    (true, 0) | (false, 1) => {}
                    // O5: a create_chats wait=true shows no wait_for; whether
                    // the result arrived is check_results' call.
                    (false, 0) if results => {}
                    (true, n) => failures.push(format!(
                        "{child}: the parent waited on it and still got {n} report(s)"
                    )),
                    (false, n) => failures.push(format!("{child}: {n} reports, expected 1")),
                }
            }
            if rendered
                .last()
                .is_none_or(|m| m.role != halterio_doc::MessageRole::Assistant)
            {
                failures.push("the parent never answered its reports".into());
            }
            if results {
                check_results(halterio, &children, &reports, &mut failures).await?;
            }
            if failures.is_empty() {
                println!("PASS in {:?}", started.elapsed());
                return Ok(());
            }
            for failure in &failures {
                println!("FAIL: {failure}");
            }
            bail!("{} check(s) failed", failures.len());
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = args()?;
    let halterio = Arc::new(Halterio::new(
        args.port,
        Some(args.data_dir.clone()),
        Origin::default(),
    ));
    let tools = Tools::new(halterio.clone());
    let device = halterio.local_device_id().await?;
    let harnesses = tool_json(
        tools
            .call("list_harnesses", json!({}))
            .await
            .map_err(anyhow::Error::msg)?,
    );
    let claude = harnesses["harnesses"]
        .as_array()
        .and_then(|list| list.iter().find(|h| h["id"] == "claude-code"))
        .cloned()
        .unwrap_or(Value::Null);
    println!("claude-code on this engine: {claude}");
    ensure!(
        claude["connected"] == true,
        "claude-code isn't connected here"
    );

    let repo = make_repo(&args.work)?;
    let space_id = uuid::Uuid::new_v4().to_string();
    halterio
        .mutate(json!({
            "op": "createSpace", "spaceId": space_id, "deviceId": device,
            "path": repo.to_string_lossy(), "gitDetected": true,
        }))
        .await?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while !halterio.spaces().await?.iter().any(|s| s.id == space_id) {
        ensure!(Instant::now() < deadline, "the project never appeared");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    println!("project {space_id} at {}", repo.display());

    match args.scenario.as_str() {
        "budget" => set_limits(&args.data_dir, 1, 2)?,
        "depth2" => set_limits(&args.data_dir, 2, 8)?,
        "depth-refused" => set_limits(&args.data_dir, 1, 8)?,
        _ => {}
    }
    println!("limits: {:?}", halterio.orchestration_settings().await?);

    let parent_model = args.parent_model.as_deref().unwrap_or(&args.model);
    let started = Instant::now();
    // budget: how many side chats run at once, sampled while the parent works.
    let peak = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let sampler = (args.scenario == "budget").then(|| {
        let (halterio, peak) = (halterio.clone(), peak.clone());
        tokio::spawn(async move {
            loop {
                if let (Ok(chats), Ok(sessions)) =
                    (halterio.chats().await, halterio.sessions().await)
                {
                    let running = chats
                        .iter()
                        .filter(|c| c.parent_chat_id.is_some() && working(&sessions, &c.id))
                        .count();
                    peak.fetch_max(running, std::sync::atomic::Ordering::Relaxed);
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        })
    });
    let created = tool_json(
        tools
            .call(
                "create_chat",
                json!({
                    "kind": "chat", "project": space_id, "harness": "claude-code",
                    "model": parent_model, "title": "Orchestration live parent",
                    "prompt": match args.scenario.as_str() {
                        "natural" => natural_prompt(&space_id, &args.model),
                        "wake" => wake_prompt(&space_id, &args.model),
                        "wake-natural" => wake_natural_prompt(&space_id, &args.model),
                        "wake-busy" => wake_busy_prompt(&space_id, &args.model),
                        "result" => result_prompt(&space_id, &args.model),
                        "result-wait" => result_wait_prompt(&space_id, &args.model),
                        "result-natural" => result_natural_prompt(&space_id, &args.model),
                        "handback" => handback_prompt(&space_id, &args.model),
                        "handback-natural" => handback_natural_prompt(&space_id, &args.model),
                        "attention" => attention_prompt(&space_id, &args.model),
                        "rejected" => rejected_prompt(&space_id, &args.model),
                        "rejected-wake" => rejected_wake_prompt(&space_id, &args.model),
                        "budget" => budget_prompt(&space_id, &args.model),
                        "depth2" | "depth-refused" => depth_prompt(&space_id, &args.model),
                        _ => parent_prompt(&space_id, &args.model),
                    },
                    "wait": true, "timeout_secs": 900,
                }),
            )
            .await
            .map_err(anyhow::Error::msg)?,
    );
    let parent = created["chatId"]
        .as_str()
        .context("no parent id")?
        .to_owned();
    println!(
        "parent {parent}: {} after {:?}",
        created["turn"]["outcome"],
        started.elapsed()
    );
    for reply in created["turn"]["replies"].as_array().into_iter().flatten() {
        println!(
            "--- parent reply ---\n{}",
            reply["text"].as_str().unwrap_or("")
        );
    }

    if let Some(sampler) = sampler {
        sampler.abort();
        let reply = created["turn"]["replies"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| r["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        return check_budget(
            &halterio,
            &parent,
            &reply,
            peak.load(std::sync::atomic::Ordering::Relaxed),
            started,
        )
        .await;
    }
    if args.scenario.starts_with("depth") {
        return check_depth(
            &halterio,
            &parent,
            &repo,
            args.scenario == "depth2",
            started,
        )
        .await;
    }
    if args.scenario == "attention" {
        return check_attention(
            &halterio,
            &tools,
            &parent,
            &repo,
            args.engine_log.as_deref(),
            args.answer,
            started,
        )
        .await;
    }
    if args.scenario.starts_with("rejected") {
        return check_rejected(
            &halterio,
            &parent,
            &repo,
            args.scenario == "rejected",
            started,
        )
        .await;
    }
    if args.scenario.starts_with("handback") {
        return check_handback(
            &halterio,
            &parent,
            &repo,
            args.scenario == "handback-natural",
            started,
        )
        .await;
    }
    if args.scenario.starts_with("wake") || args.scenario.starts_with("result") {
        return check_wake(
            &halterio,
            &parent,
            started,
            args.scenario.starts_with("result"),
        )
        .await;
    }

    // What the parent did, from its transcript rather than its reply.
    let entries = halterio.transcript(&parent).await?;
    let rendered = render_entries(
        &entries,
        RenderOptions {
            include_reasoning: false,
            include_tools: true,
        },
    );
    let transcript = serde_json::to_string(&rendered)?;
    let used = |tool: &str| transcript.matches(tool).count();
    println!(
        "parent tool mentions: create_chats {}, wait_for_chats {}, get_chat {}",
        used("create_chats"),
        used("wait_for_chats"),
        used("get_chat")
    );

    // The children, as the engine has them.
    let children: Vec<_> = halterio
        .chats()
        .await?
        .into_iter()
        .filter(|c| c.parent_chat_id.as_deref() == Some(parent.as_str()))
        .collect();
    println!("children: {}", children.len());
    let mut failures = Vec::new();
    let mut cwds = Vec::new();
    for child in &children {
        let cwd = child.cwd.clone().unwrap_or_default();
        let branch = child.branch.clone().unwrap_or_default();
        let files: Vec<String> = std::fs::read_dir(&cwd)
            .map(|dir| {
                dir.filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .filter(|n| n != ".git")
                    .collect()
            })
            .unwrap_or_default();
        println!("  {} cwd={cwd} branch={branch} files={files:?}", child.id);
        if !branch.starts_with("halterio/") {
            failures.push(format!("{}: branch {branch:?} isn't halterio/…", child.id));
        }
        if Path::new(&cwd) == repo.as_path() || cwd.is_empty() {
            failures.push(format!("{}: ran in the project checkout", child.id));
        }
        if !files.iter().any(|f| EXPECTED.contains(&f.as_str())) {
            failures.push(format!("{}: wrote neither file in its worktree", child.id));
        }
        cwds.push(cwd);
    }
    cwds.sort();
    cwds.dedup();
    let expected = if args.scenario == "natural" { 3 } else { 2 };
    if children.len() != expected {
        failures.push(format!(
            "expected {expected} children, found {}",
            children.len()
        ));
    } else if cwds.len() != expected {
        failures.push("the children shared a folder".into());
    }
    let status = git(&repo, &["status", "--porcelain"])?;
    if !status.is_empty() {
        failures.push(format!("the project checkout changed: {status}"));
    }
    println!("git worktree list:\n{}", git(&repo, &["worktree", "list"])?);
    // Natural: create_chats with wait=true is a fine way to collect them too.
    if args.scenario != "natural" && used("wait_for_chats") == 0 {
        failures.push("the parent never called wait_for_chats".into());
    }
    if created["turn"]["outcome"] != "completed" {
        failures.push(format!("parent turn: {}", created["turn"]["outcome"]));
    }

    if failures.is_empty() {
        println!("PASS in {:?}", started.elapsed());
        Ok(())
    } else {
        for failure in &failures {
            println!("FAIL: {failure}");
        }
        bail!("{} check(s) failed", failures.len())
    }
}
