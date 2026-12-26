//! O8: the whole orchestration flow on real agents, across harnesses. A
//! Claude parent fans out one side chat per harness, each in its own
//! worktree; it collects them with `wait_for_chats { until: "any" }` (or
//! their reports), merges their branches, and hands them back with
//! `archive_chat { remove_worktree }`. The checks read the repo and the
//! engine, never the parent's own account of what happened.
//!
//! Opt-in, because it spends real model quota on every harness it names:
//!
//! ```sh
//! HALTERIO_TEST_HARNESS=codex,cursor,claude HALTERIO_TEST_MODEL=claude-haiku-4-5 \
//!   cargo test -p halterio --test orchestration_live -- --ignored --nocapture
//! ```
//!
//! - `HALTERIO_TEST_HARNESS`: the children's harnesses, comma-separated
//!   (`codex`, `cursor`, `claude`; any `list_harnesses` id works). Each must
//!   be connected here, or the test stops before any model runs.
//! - `HALTERIO_TEST_MODEL`: the Claude parent's model (Haiku by default).
//! - `HALTERIO_TEST_CHILD_MODELS`: `harness=model[:reasoning]` pairs, such as
//!   `codex=gpt-6-luna:low,claude-code=claude-haiku-4-5`; cheap defaults
//!   otherwise, and the harness's own default for any other harness.
//! - `HALTERIO_TEST_SCENARIO`: `scripted` (the prompt names each step and
//!   tool, the default) or `natural` (it asks for the outcome and names no
//!   tool).
//! - `HALTERIO_TEST_KEEP=1` keeps the engine's folder for a look afterwards.
//!
//! The engine is this build's own `halterio headless`, with its own data dir,
//! port and worktrees folder, so it never touches a running app, and it is
//! the binary the engine re-execs as `halterio mcp` for every agent. That is
//! why this is a test of the app crate: an in-process engine would inject
//! the test binary as the agents' MCP server. Runs of this test can go in
//! parallel; each starts its own engine.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use halterio_doc::MessageRole;
use halterio_mcp::{Halterio, Origin, RenderOptions, RenderedMessage, Tools, render_entries};
use halterio_proto::SessionStatus;
use serde_json::{Value, json};

/// One side chat to start: which harness, which model, and the file it adds.
#[derive(Clone, Debug)]
struct ChildSpec {
    harness: String,
    model: Option<String>,
    reasoning: Option<String>,
    /// Its title, and the stem of the file it writes (`codex.txt`).
    name: String,
}

impl ChildSpec {
    fn file(&self) -> String {
        format!("{}.txt", self.name)
    }

    fn word(&self) -> String {
        self.name.to_uppercase()
    }

    fn task(&self) -> String {
        format!(
            "Create {} in the current directory containing the single word {}, commit it with git, then reply DONE.",
            self.file(),
            self.word()
        )
    }

    /// The create_chats request fields, as the parent should pass them.
    fn fields(&self) -> String {
        let mut fields = format!("harness \"{}\"", self.harness);
        if let Some(model) = &self.model {
            fields.push_str(&format!(", model \"{model}\""));
        }
        if let Some(reasoning) = &self.reasoning {
            fields.push_str(&format!(", reasoning \"{reasoning}\""));
        }
        fields
    }
}

fn harness_id(name: &str) -> String {
    match name.trim() {
        "claude" => "claude-code".to_owned(),
        other => other.to_owned(),
    }
}

/// Short, file-safe names: `claude-code` → `claude`.
fn short_name(harness: &str) -> String {
    harness.split('-').next().unwrap_or(harness).to_owned()
}

fn child_specs() -> Vec<ChildSpec> {
    let list = std::env::var("HALTERIO_TEST_HARNESS")
        .expect("HALTERIO_TEST_HARNESS: the children's harnesses, e.g. codex,cursor,claude");
    let overrides: Vec<(String, String)> = std::env::var("HALTERIO_TEST_CHILD_MODELS")
        .unwrap_or_default()
        .split(',')
        .filter_map(|pair| pair.split_once('='))
        .map(|(h, m)| (harness_id(h), m.trim().to_owned()))
        .collect();
    let specs: Vec<ChildSpec> = list
        .split(',')
        .filter(|s| !s.trim().is_empty())
        .map(|raw| {
            let harness = harness_id(raw);
            let chosen = overrides
                .iter()
                .find(|(h, _)| *h == harness)
                .map(|(_, m)| m.clone())
                .or_else(|| match harness.as_str() {
                    // The fast tiers: a one-file commit needs no more.
                    "claude-code" => Some("claude-haiku-4-5".to_owned()),
                    "codex" => Some("gpt-6-luna:low".to_owned()),
                    _ => None,
                });
            let (model, reasoning) = match chosen {
                Some(m) => match m.split_once(':') {
                    Some((m, r)) => (Some(m.to_owned()), Some(r.to_owned())),
                    None => (Some(m), None),
                },
                None => (None, None),
            };
            ChildSpec {
                name: short_name(&harness),
                harness,
                model,
                reasoning,
            }
        })
        .collect();
    assert!(!specs.is_empty(), "HALTERIO_TEST_HARNESS names no harness");
    let mut names: Vec<&str> = specs.iter().map(|s| s.name.as_str()).collect();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), specs.len(), "name each harness once");
    specs
}

fn scripted_prompt(project: &str, children: &[ChildSpec]) -> String {
    let requests: Vec<String> = children
        .iter()
        .map(|c| {
            format!(
                "title \"{}\", {}, prompt \"{}\"",
                c.name,
                c.fields(),
                c.task()
            )
        })
        .collect();
    format!(
        "You are checking Halterio's orchestration across agent harnesses. Use the Halterio MCP tools and git in your own checkout; don't create or edit files yourself.\n\
1. Call create_chats once with {n} requests, each with project \"{project}\", worktree true and wait false, and: {requests}.\n\
2. Collect them with wait_for_chats, until \"any\": each time it returns, note the side chats that settled and call it again with only the pending ids, until none is pending.\n\
3. Call get_chat on each side chat and look at its checkout. Merge the branch of each one that has a commit ahead and nothing uncommitted into your current branch, with git in your own checkout (git merge --no-edit <branch>).\n\
4. Call archive_chat with remove_worktree true on each side chat you merged, without force.\n\
Reply with one line per side chat: its title, its harness, the outcome its wait gave and its result if it reported one, its branch, and what archive_chat did.",
        n = children.len(),
        requests = requests.join("; "),
    )
}

/// Names no tool: whether the parent reaches for worktrees, wait-for-any and
/// hand-back on its own is what this checks.
fn natural_prompt(project: &str, children: &[ChildSpec]) -> String {
    let who: Vec<String> = children
        .iter()
        .map(|c| {
            format!(
                "one on {} adds {} containing {}",
                c.fields(),
                c.file(),
                c.word()
            )
        })
        .collect();
    format!(
        "In project {project}, I want {n} side chats working in parallel, each on its own branch, one per agent harness: {who}. Each commits its file. \
Look at each one's work as soon as it finishes instead of waiting for the slowest. When all are done, merge their work into the branch you're on, clean up after them, and tell me what each one did.",
        n = children.len(),
        who = who.join("; "),
    )
}

/// The isolated engine, and every process it started, gone on drop.
struct Engine {
    child: Child,
    port: u16,
    dir: Option<tempfile::TempDir>,
    root: PathBuf,
}

impl Engine {
    fn start() -> Engine {
        let dir = tempfile::Builder::new()
            .prefix("halterio-o8-")
            .tempdir()
            .unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        for sub in ["data", "worktrees", "work"] {
            std::fs::create_dir_all(root.join(sub)).unwrap();
        }
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let log = std::fs::File::create(root.join("engine.log")).unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_halterio"))
            .arg("headless")
            .env("HALTERIO_DATA_DIR", root.join("data"))
            .env("HALTERIO_IPC_PORT", port.to_string())
            .env("HALTERIO_WORKTREES_DIR", root.join("worktrees"))
            .env("HALTERIO_DISABLE_NOTIFICATIONS", "1")
            .env("HALTERIO_AUTO_UPDATE", "0")
            .env("RUST_LOG", "info")
            .stdin(Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .expect("start halterio headless");
        println!("engine {} on port {port} in {}", child.id(), root.display());
        Engine {
            child,
            port,
            dir: Some(dir),
            root,
        }
    }

    fn data(&self) -> PathBuf {
        self.root.join("data")
    }
}

/// Every process below `pid`, deepest last.
fn descendants(pid: u32) -> Vec<u32> {
    let mut found = Vec::new();
    let mut queue = vec![pid];
    while let Some(parent) = queue.pop() {
        let out = Command::new("pgrep")
            .args(["-P", &parent.to_string()])
            .output();
        let Ok(out) = out else { continue };
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            if let Ok(child) = line.trim().parse::<u32>() {
                found.push(child);
                queue.push(child);
            }
        }
    }
    found
}

fn signal(pids: &[u32], sig: &str) {
    if pids.is_empty() {
        return;
    }
    let _ = Command::new("kill")
        .arg(sig)
        .args(pids.iter().map(u32::to_string))
        .stderr(Stdio::null())
        .status();
}

impl Drop for Engine {
    fn drop(&mut self) {
        // Agents outlive an engine that is killed outright: take them all by
        // PID, the tree first, then anything still naming this folder.
        let mut pids = descendants(self.child.id());
        pids.push(self.child.id());
        signal(&pids, "-TERM");
        std::thread::sleep(Duration::from_secs(2));
        if let Ok(out) = Command::new("pgrep")
            .args(["-f", &self.root.to_string_lossy()])
            .output()
        {
            pids.extend(
                String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .filter_map(|l| l.trim().parse::<u32>().ok()),
            );
        }
        signal(&pids, "-KILL");
        let _ = self.child.wait();
        if std::env::var_os("HALTERIO_TEST_KEEP").is_some() {
            if let Some(dir) = self.dir.take() {
                println!("kept {}", dir.keep().display());
            }
        }
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn make_repo(work: &Path) -> PathBuf {
    let repo = work.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    // Every agent's commits and merges must not depend on global config.
    git(&repo, &["config", "user.name", "Live"]);
    git(&repo, &["config", "user.email", "live@example.invalid"]);
    std::fs::write(repo.join("README.md"), "# Orchestration live test\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "init"]);
    repo
}

fn tool_json(result: Value) -> Value {
    if let Some(structured) = result.get("structuredContent") {
        return structured.clone();
    }
    result["content"][0]["text"]
        .as_str()
        .and_then(|t| serde_json::from_str(t).ok())
        .unwrap_or(result)
}

async fn rendered(halterio: &Halterio, chat: &str) -> Vec<RenderedMessage> {
    render_entries(
        &halterio.transcript(chat).await.unwrap(),
        RenderOptions {
            include_reasoning: false,
            include_tools: true,
        },
    )
}

fn reports_in(view: &[RenderedMessage]) -> Vec<String> {
    view.iter()
        .filter(|m| m.role == MessageRole::User && m.text.starts_with("[Report"))
        .map(|m| m.text.clone())
        .collect()
}

/// The parent's `wait_for_chats` calls as it made them: `(until, chats)`.
/// The chat doc keeps no MCP tool input, so this reads the host's run
/// journal (`profiles/local/journals/<chat>.jsonl`, signed out). `until`
/// defaults to any. A later wait on fewer chats shows an earlier one came
/// back with some still pending.
fn waits_in(data: &Path, chat: &str) -> Vec<(String, usize)> {
    let path = data.join(format!("profiles/local/journals/{chat}.jsonl"));
    std::fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("{}: {err}", path.display()))
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|line| {
            line["event"]["type"] == "toolCall"
                && line["event"]["call"]["kind"] == "mcp"
                && line["event"]["call"]["tool"] == "wait_for_chats"
        })
        .map(|line| {
            let input = &line["event"]["call"]["input"];
            (
                input["until"].as_str().unwrap_or("any").to_owned(),
                input["chats"].as_array().map_or(0, Vec::len),
            )
        })
        .collect()
}

fn busy(sessions: &[halterio_proto::Session], id: &str) -> bool {
    sessions.iter().any(|s| {
        s.chat_id == id
            && matches!(
                s.status,
                SessionStatus::Working | SessionStatus::AwaitingInput
            )
    })
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "uses real model quota on every harness named in HALTERIO_TEST_HARNESS"]
async fn claude_parent_fans_out_across_harnesses_and_hands_back() {
    let children = child_specs();
    let parent_model =
        std::env::var("HALTERIO_TEST_MODEL").unwrap_or_else(|_| "claude-haiku-4-5".into());
    let natural = match std::env::var("HALTERIO_TEST_SCENARIO").as_deref() {
        Ok("natural") => true,
        Ok("scripted") | Err(_) => false,
        Ok(other) => panic!("HALTERIO_TEST_SCENARIO {other:?}: scripted or natural"),
    };
    let engine = Engine::start();
    let halterio = Arc::new(Halterio::new(
        engine.port,
        Some(engine.data()),
        Origin::default(),
    ));
    let tools = Tools::new(halterio.clone());
    let deadline = Instant::now() + Duration::from_secs(90);
    let device = loop {
        match halterio.local_device_id().await {
            Ok(device) => break device,
            Err(err) if Instant::now() > deadline => panic!("the engine never answered: {err}"),
            Err(_) => tokio::time::sleep(Duration::from_millis(250)).await,
        }
    };

    // Every harness this round needs must be usable here, before any quota.
    let listed = tool_json(tools.call("list_harnesses", json!({})).await.unwrap());
    let connected = |id: &str| {
        listed["harnesses"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|h| h["id"] == id && h["connected"] == true)
    };
    let missing: Vec<&str> = std::iter::once("claude-code")
        .chain(children.iter().map(|c| c.harness.as_str()))
        .filter(|id| !connected(id))
        .collect();
    assert!(
        missing.is_empty(),
        "not connected on this machine: {missing:?} (list_harnesses: {listed}); sign in, or leave them out of HALTERIO_TEST_HARNESS"
    );

    let repo = make_repo(&engine.root.join("work"));
    let space = uuid::Uuid::new_v4().to_string();
    halterio
        .mutate(json!({
            "op": "createSpace", "spaceId": space, "deviceId": device,
            "path": repo.to_string_lossy(), "gitDetected": true,
        }))
        .await
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !halterio
        .spaces()
        .await
        .unwrap()
        .iter()
        .any(|s| s.id == space)
    {
        assert!(Instant::now() < deadline, "the project never appeared");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let started = Instant::now();
    let started_at = chrono::Utc::now();
    let prompt = if natural {
        natural_prompt(&space, &children)
    } else {
        scripted_prompt(&space, &children)
    };
    println!(
        "parent {parent_model}, {} scenario, children {children:?}",
        if natural { "natural" } else { "scripted" }
    );
    let created = tool_json(
        tools
            .call(
                "create_chat",
                json!({
                    "kind": "chat", "project": space, "harness": "claude-code",
                    "model": parent_model, "title": "O8 live parent",
                    "prompt": prompt, "wait": true, "timeout_secs": 1200,
                }),
            )
            .await
            .unwrap(),
    );
    let parent = created["chatId"].as_str().expect("no parent id").to_owned();
    println!(
        "parent {parent}: first turn {} after {:?}",
        created["turn"]["outcome"],
        started.elapsed()
    );

    // A parent that relied on reports gets more turns: follow it until it,
    // and every side chat, has been quiet long enough for a held-back report
    // to have gone out.
    let deadline = Instant::now() + Duration::from_secs(1200);
    let mut ran = std::collections::HashSet::new();
    let mut quiet_since: Option<(usize, Instant)> = None;
    let settled = loop {
        let kids: Vec<_> = halterio
            .chats()
            .await
            .unwrap()
            .into_iter()
            .filter(|c| c.parent_chat_id.as_deref() == Some(parent.as_str()))
            .collect();
        let sessions = halterio.sessions().await.unwrap();
        for kid in &kids {
            let finished = sessions
                .iter()
                .any(|s| s.chat_id == kid.id && s.last_turn_outcome.is_some());
            if busy(&sessions, &kid.id) || finished {
                ran.insert(kid.id.clone());
            }
        }
        let view = rendered(&halterio, &parent).await;
        let answered = view
            .last()
            .is_some_and(|m| m.role == MessageRole::Assistant);
        let quiet = !busy(&sessions, &parent)
            && answered
            && kids.len() >= children.len()
            && kids
                .iter()
                .all(|k| ran.contains(&k.id) && !busy(&sessions, &k.id));
        quiet_since = match quiet_since {
            Some((len, since)) if quiet && len == view.len() => Some((len, since)),
            _ if quiet => Some((view.len(), Instant::now())),
            _ => None,
        };
        if quiet_since.is_some_and(|(_, since)| since.elapsed() > Duration::from_secs(12)) {
            break true;
        }
        if Instant::now() > deadline {
            break false;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    };

    let mut failures = Vec::new();
    if !settled {
        failures.push("the round never settled".to_owned());
    }
    let view = rendered(&halterio, &parent).await;
    let parent_tools: Vec<String> = view.iter().flat_map(|m| m.tools.clone()).collect();
    let used = |name: &str| parent_tools.iter().filter(|t| t.contains(name)).count();
    let reports = reports_in(&view);
    println!("parent tools: {parent_tools:?}");
    println!("reports to the parent: {}", reports.len());
    for report in &reports {
        println!(
            "--- report ---\n{}",
            report.lines().take(4).collect::<Vec<_>>().join("\n")
        );
    }
    if let Some(last) = view.last() {
        println!("--- parent's last reply ---\n{}", last.text);
    }

    // What happened, from the engine and the repo.
    let kids: Vec<_> = halterio
        .chats()
        .await
        .unwrap()
        .into_iter()
        .filter(|c| c.parent_chat_id.as_deref() == Some(parent.as_str()))
        .collect();
    let on_main = git(&repo, &["ls-tree", "--name-only", "HEAD"]);
    let branches_left = git(&repo, &["branch", "--list", "halterio/*"]);
    println!("main has: {}", on_main.replace('\n', " "));
    println!(
        "halterio branches left: {}",
        branches_left.replace('\n', " ")
    );
    println!("git worktree list:\n{}", git(&repo, &["worktree", "list"]));
    if kids.len() != children.len() {
        failures.push(format!(
            "expected {} side chats, found {}",
            children.len(),
            kids.len()
        ));
    }
    let waited = used("wait_for_") > 0;
    let waits = waits_in(&engine.data(), &parent);
    println!("parent's wait_for_chats calls (until, chats): {waits:?}");
    let sessions = halterio.sessions().await.unwrap();
    for spec in &children {
        let found: Vec<_> = kids
            .iter()
            .filter(|k| {
                k.config.as_ref().is_some_and(|c| {
                    serde_json::to_value(c.harness).ok() == Some(json!(spec.harness))
                })
            })
            .collect();
        let [kid] = found.as_slice() else {
            failures.push(format!(
                "{}: expected one side chat on it, found {}",
                spec.harness,
                found.len()
            ));
            continue;
        };
        let entries = halterio.transcript(&kid.id).await.unwrap();
        let result = halterio_doc::latest_result(&entries)
            .map(|r| format!("{} {:?}", r.status.as_str(), r.summary))
            .unwrap_or_else(|| "none (the parent got its last reply)".into());
        let kid_tools: Vec<String> = render_entries(&entries, RenderOptions::default())
            .iter()
            .flat_map(|m| m.tools.clone())
            .collect();
        let outcome = sessions
            .iter()
            .find(|s| s.chat_id == kid.id)
            .and_then(|s| s.last_turn_outcome.as_ref())
            .map(|o| {
                let secs = (o.finished_at - started_at).num_seconds();
                format!("{:?} at {secs} s", o.status)
            });
        let branch = kid.branch.clone().unwrap_or_default();
        let cwd = kid.cwd.clone().unwrap_or_default();
        let worktree_left = !cwd.is_empty() && Path::new(&cwd).exists();
        let branch_left = branches_left
            .lines()
            .any(|l| l.trim_start_matches(['*', '+', ' ']) == branch);
        let reported = reports.iter().any(|r| r.contains(&kid.id));
        println!(
            "  {} {} ({:?}): turn {outcome:?}, result {result}, branch {branch}, archived {}, worktree left {worktree_left}, branch left {branch_left}, report {reported}; its tools {kid_tools:?}",
            spec.harness, kid.id, spec.model, kid.archived
        );
        if !branch.starts_with("halterio/") {
            failures.push(format!(
                "{}: ran on {branch:?}, not a halterio/ worktree",
                spec.harness
            ));
        }
        if !on_main.lines().any(|f| f == spec.file()) {
            failures.push(format!(
                "{}: {} isn't merged on main",
                spec.harness,
                spec.file()
            ));
        }
        if !kid.archived || worktree_left || branch_left {
            failures.push(format!(
                "{}: not handed back (archived {}, worktree left {worktree_left}, branch left {branch_left})",
                spec.harness, kid.archived
            ));
        }
        // The parent learned how it ended: from a wait, or from its report.
        if !waited && !reported {
            failures.push(format!(
                "{}: the parent neither waited on it nor got its report",
                spec.harness
            ));
        }
    }
    if !natural {
        if !waits.iter().any(|(until, _)| until == "any") {
            failures.push("the parent never called wait_for_chats until any".into());
        }
        if used("archive_chat") < children.len() {
            failures.push("the parent didn't archive_chat every side chat".into());
        }
    }
    let status = git(&repo, &["status", "--porcelain"]);
    if !status.is_empty() {
        failures.push(format!("the project checkout is dirty: {status}"));
    }
    let head = git(&repo, &["rev-parse", "--abbrev-ref", "HEAD"]);
    if head != "main" {
        failures.push(format!("the project checkout moved to {head}"));
    }
    for failure in &failures {
        println!("FAIL: {failure}");
    }
    assert!(
        failures.is_empty(),
        "{} check(s) failed after {:?}; engine log: {}",
        failures.len(),
        started.elapsed(),
        engine.root.join("engine.log").display()
    );
    println!("PASS in {:?}", started.elapsed());
}
