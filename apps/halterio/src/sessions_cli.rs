//! `halterio sessions …` (IM22, experimental): list, start, message and read
//! sessions from a terminal or a script, over the running engine's
//! authenticated IPC — no new port or token, like `halterio automations`.
//!
//! Every command is the Halterio MCP tool an agent would call (`list_chats`,
//! `create_chat`, `send_message`, `read_chat`), run in-process through
//! `halterio_mcp::Tools`, so a session started here is started exactly the
//! way an agent starts one, and `--json` prints that tool's result. The JSON
//! is the contract; the text output may change. Run from inside a session's
//! agent (`HALTERIO_CHAT_ID` set), a send is attributed to that session and a
//! session can't message itself, as over MCP.
//!
//! Left out on purpose (the first version): commands run on a device,
//! terminals, pull requests, archive and delete.

use std::collections::HashSet;
use std::io::Read as _;
use std::sync::Arc;
use std::time::Duration;

use clap::{Subcommand, ValueEnum};
use halterio_doc::{MessageStatus, TranscriptFrame, apply_transcript_frame};
use halterio_mcp::{Halterio, Origin, RenderOptions, Tools, render_entries};
use halterio_rpc::methods;
use serde_json::{Value, json};

/// Exit status of `--wait` when the turn didn't settle in time.
pub const TIMED_OUT_EXIT: i32 = 124;

#[derive(Subcommand, Debug, PartialEq)]
pub enum SessionsCommand {
    /// List sessions, newest activity first.
    List {
        /// Only sessions in this project (id, path or name).
        #[arg(long)]
        project: Option<String>,
        /// Only sessions on this computer (id or name).
        #[arg(long)]
        device: Option<String>,
        /// Only sessions in this state.
        #[arg(long, value_enum)]
        state: Option<State>,
        /// Include archived sessions.
        #[arg(long)]
        archived: bool,
        #[arg(long, default_value_t = 50)]
        limit: usize,
        /// Print the `list_chats` result as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Start a session and send it its first prompt (`-` reads it from stdin).
    New {
        /// Project to work in (id, path or name). Without one the session
        /// gets a scratch folder of its own.
        #[arg(long)]
        project: Option<String>,
        /// The computer to run it on (id or name); this one when omitted.
        #[arg(long)]
        device: Option<String>,
        /// Agent: claude-code (or claude), codex, cursor, … The first
        /// signed-in agent when omitted, Claude Code first.
        #[arg(long)]
        agent: Option<String>,
        /// Model id (see the model picker); the agent’s default when omitted.
        #[arg(long)]
        model: Option<String>,
        /// Work in a new git worktree of the project, on a branch of its own.
        #[arg(long)]
        worktree: bool,
        /// With `--worktree`: what to branch from (HEAD by default).
        #[arg(long, requires = "worktree")]
        base: Option<String>,
        /// Sidebar title; otherwise the session titles itself.
        #[arg(long)]
        title: Option<String>,
        #[command(flatten)]
        wait: WaitArgs,
        /// Print the `create_chat` result as JSON.
        #[arg(long)]
        json: bool,
        prompt: Vec<String>,
    },
    /// Send a message to a session (`-` reads it from stdin). A busy session
    /// takes it the way the composer would.
    Send {
        /// Session id, id prefix or exact title.
        session: String,
        #[command(flatten)]
        wait: WaitArgs,
        /// Print the `send_message` result as JSON.
        #[arg(long)]
        json: bool,
        #[arg(required = true)]
        text: Vec<String>,
    },
    /// Print a session’s messages. `--follow` keeps printing new ones until
    /// you stop it (Ctrl-C); with `--json` it prints one message per line.
    Log {
        /// Session id, id prefix or exact title.
        session: String,
        /// How many of the newest messages to print.
        #[arg(long, default_value_t = 40)]
        limit: usize,
        #[arg(long, short)]
        follow: bool,
        /// Include the model’s thinking.
        #[arg(long)]
        reasoning: bool,
        /// Print the `read_chat` result as JSON; with `--follow`, one
        /// message per line.
        #[arg(long)]
        json: bool,
    },
}

#[derive(clap::Args, Debug, PartialEq)]
pub struct WaitArgs {
    /// Wait for the turn to finish and print the reply. Exits 1 when it
    /// errored, was interrupted or was refused, 124 when it timed out.
    #[arg(long)]
    pub wait: bool,
    /// With `--wait`: how long to wait, in seconds (at most 3600).
    #[arg(long, default_value_t = 600)]
    pub timeout: u64,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Working,
    AwaitingInput,
    Completed,
    Errored,
    Idle,
}

impl State {
    /// The `status` value `list_chats` reports.
    fn status(self) -> &'static str {
        match self {
            State::Working => "working",
            State::AwaitingInput => "awaitingInput",
            State::Completed => "completed",
            State::Errored => "errored",
            State::Idle => "idle",
        }
    }
}

pub async fn run(
    ipc_port: u16,
    data_dir: &std::path::Path,
    command: SessionsCommand,
) -> anyhow::Result<()> {
    let halterio = Arc::new(Halterio::new(
        ipc_port,
        Some(data_dir.to_owned()),
        Origin::from_env(),
    ));
    let tools = Tools::new(halterio.clone());
    let call = |name: &'static str, args: Value| {
        let tools = &tools;
        async move {
            tools
                .call(name, args)
                .await
                .map_err(|e| anyhow::Error::msg(cli_words(&e)))
        }
    };
    match command {
        SessionsCommand::List {
            project,
            device,
            state,
            archived,
            limit,
            json,
        } => {
            let limit = limit.clamp(1, 500);
            let mut listed = call(
                "list_chats",
                list_args(
                    project.as_deref(),
                    device.as_deref(),
                    state,
                    archived,
                    limit,
                ),
            )
            .await?;
            if let Some(state) = state {
                filter_state(&mut listed, state, limit);
            }
            if json {
                println!("{listed}");
            } else {
                print_list(&listed);
            }
        }
        SessionsCommand::New {
            project,
            device,
            agent,
            model,
            worktree,
            base,
            title,
            wait,
            json,
            prompt,
        } => {
            let prompt = text_arg(&prompt)?;
            let args = new_args(NewArgs {
                project,
                device,
                agent,
                model,
                worktree: worktree.then(|| base.unwrap_or_else(|| "HEAD".into())),
                title,
                prompt,
                wait: &wait,
            });
            let created = call("create_chat", args).await?;
            if json {
                println!("{created}");
            } else {
                print_created(&created);
            }
            exit_for_turn(&created);
        }
        SessionsCommand::Send {
            session,
            wait,
            json,
            text,
        } => {
            let text = text_arg(&text)?.unwrap_or_default();
            let sent = call("send_message", send_args(&session, &text, &wait)).await?;
            if json {
                println!("{sent}");
            } else {
                print_sent(&sent);
            }
            exit_for_turn(&sent);
        }
        SessionsCommand::Log {
            session,
            limit,
            follow,
            reasoning,
            json,
        } => {
            let options = RenderOptions {
                include_reasoning: reasoning,
                include_tools: true,
            };
            if follow {
                let chat = halterio
                    .resolve_chat(&session)
                    .await
                    .map_err(|e| anyhow::Error::msg(cli_words(&format!("{e:#}"))))?;
                return follow_log(&halterio, &chat, limit.clamp(1, 500), options, json).await;
            }
            let read = call(
                "read_chat",
                json!({
                    "chat": session,
                    "limit": limit.clamp(1, 500),
                    "include_reasoning": reasoning,
                }),
            )
            .await?;
            if json {
                println!("{read}");
            } else {
                let messages = read["messages"].as_array().cloned().unwrap_or_default();
                let older = read["olderRemaining"].as_u64().unwrap_or(0);
                if older > 0 {
                    println!("({older} older messages; use --limit to see more)\n");
                }
                if messages.is_empty() {
                    println!("No messages yet.");
                }
                for message in &messages {
                    print_message(message);
                }
            }
        }
    }
    Ok(())
}

/// `list_chats` arguments. With a state filter the whole list is fetched,
/// so the filter doesn't run on a page that already dropped matches.
fn list_args(
    project: Option<&str>,
    device: Option<&str>,
    state: Option<State>,
    archived: bool,
    limit: usize,
) -> Value {
    json!({
        "project": project,
        "device": device,
        "include_archived": archived,
        "limit": if state.is_some() { 500 } else { limit },
    })
}

fn filter_state(listed: &mut Value, state: State, limit: usize) {
    let Some(chats) = listed["chats"].as_array_mut() else {
        return;
    };
    chats.retain(|c| c["status"] == state.status());
    let total = chats.len();
    chats.truncate(limit);
    listed["total"] = json!(total);
}

struct NewArgs<'a> {
    project: Option<String>,
    device: Option<String>,
    agent: Option<String>,
    model: Option<String>,
    /// The base to branch a worktree from; `None` for no worktree.
    worktree: Option<String>,
    title: Option<String>,
    prompt: Option<String>,
    wait: &'a WaitArgs,
}

/// `create_chat` arguments: always a standalone session (kind `chat`), even
/// when an agent runs the command, so it never becomes a side chat.
fn new_args(args: NewArgs<'_>) -> Value {
    let mut value = json!({ "kind": "chat" });
    let mut put = |key: &str, field: Option<String>| {
        if let Some(field) = field.filter(|f| !f.trim().is_empty()) {
            value[key] = json!(field);
        }
    };
    put("project", args.project);
    put("device", args.device);
    put("harness", args.agent.map(|a| harness_id(&a)));
    put("model", args.model);
    put("title", args.title);
    put("prompt", args.prompt);
    if let Some(base) = args.worktree {
        value["worktree"] = json!({ "base": base });
    }
    if args.wait.wait {
        value["wait"] = json!(true);
        value["timeout_secs"] = json!(args.wait.timeout.clamp(1, 3600));
    }
    value
}

fn send_args(session: &str, text: &str, wait: &WaitArgs) -> Value {
    let mut value = json!({ "chat": session, "text": text });
    if wait.wait {
        value["wait"] = json!(true);
        value["timeout_secs"] = json!(wait.timeout.clamp(1, 3600));
    }
    value
}

/// The agent ids the app shows, plus `claude` for Claude Code.
fn harness_id(agent: &str) -> String {
    match agent.trim() {
        "claude" => "claude-code".to_owned(),
        other => other.to_owned(),
    }
}

/// Words joined with spaces; a lone `-` reads stdin. `None` when empty.
fn text_arg(words: &[String]) -> anyhow::Result<Option<String>> {
    let text = if words.len() == 1 && words[0] == "-" {
        let mut text = String::new();
        std::io::stdin().read_to_string(&mut text)?;
        text
    } else {
        words.join(" ")
    };
    Ok(Some(text.trim().to_owned()).filter(|t| !t.is_empty()))
}

/// After printing a waited turn: exit 1 for a turn that failed, 124 for one
/// that is still running. Without `--wait` (no `turn`) nothing happens.
fn exit_for_turn(result: &Value) {
    if let Some(code) = turn_exit_code(result) {
        std::process::exit(code);
    }
}

fn turn_exit_code(result: &Value) -> Option<i32> {
    match result["turn"]["outcome"].as_str()? {
        "completed" | "awaitingInput" => None,
        "timedOut" => Some(TIMED_OUT_EXIT),
        _ => Some(1),
    }
}

/// The MCP tools' errors point agents at other tools; point a person at the
/// commands instead.
fn cli_words(error: &str) -> String {
    [
        ("try list_chats", "see `halterio sessions list`"),
        ("try list_projects", "check the project’s name in the app"),
        ("(see list_harnesses with device)", ""),
        ("(see list_harnesses)", ""),
    ]
    .iter()
    .fold(error.to_owned(), |text, (tool, cli)| {
        text.replace(tool, cli)
    })
    .trim_end()
    .to_owned()
}

fn short(id: &str) -> &str {
    &id[..id.len().min(8)]
}

fn print_list(listed: &Value) {
    let chats = listed["chats"].as_array().cloned().unwrap_or_default();
    if chats.is_empty() {
        println!("No sessions.");
        return;
    }
    for chat in &chats {
        let title = chat["title"].as_str().unwrap_or("(untitled)");
        let mut detail = Vec::new();
        if let Some(project) = chat["project"]["name"].as_str() {
            detail.push(project.to_owned());
        }
        if let Some(harness) = chat["harness"].as_str() {
            detail.push(match chat["model"].as_str() {
                Some(model) => format!("{harness} {model}"),
                None => harness.to_owned(),
            });
        }
        if let Some(at) = chat["lastMessageAt"]
            .as_str()
            .or(chat["createdAt"].as_str())
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
        {
            detail.push(ago(at.with_timezone(&chrono::Utc)));
        }
        println!(
            "{}  {:<14} {}  ({})",
            short(chat["id"].as_str().unwrap_or("?")),
            chat["status"].as_str().unwrap_or("?"),
            title,
            detail.join(" · ")
        );
    }
    let total = listed["total"].as_u64().unwrap_or(0) as usize;
    if total > chats.len() {
        println!("… {} more; use --limit", total - chats.len());
    }
}

fn print_created(created: &Value) {
    let id = created["chatId"].as_str().unwrap_or("?");
    let project = created["project"]["name"].as_str();
    println!(
        "Started session {id} with {}{}",
        created["harness"].as_str().unwrap_or("?"),
        project.map(|p| format!(" in {p}")).unwrap_or_default()
    );
    if created["worktree"].is_object() {
        println!("It works in a new worktree, made when its first turn starts.");
    }
    // The tool's warning names MCP tools; say it for a person instead.
    if created["warning"].is_string() {
        eprintln!(
            "{} doesn’t look signed in on this computer, so its first turn may fail.",
            created["harness"].as_str().unwrap_or("The agent")
        );
    }
    print_turn(&created["turn"]);
}

fn print_sent(sent: &Value) {
    let id = sent["chatId"].as_str().unwrap_or("?");
    let how = match sent["sent"]["delivery"].as_str() {
        Some("steer") => " (into the running turn)",
        Some("queue") => " (queued until the running turn ends)",
        _ => "",
    };
    match sent["title"].as_str() {
        Some(title) => println!("Sent to “{title}” ({}){how}", short(id)),
        None => println!("Sent to {}{how}", short(id)),
    }
    print_turn(&sent["turn"]);
}

/// A waited turn: the replies, then how it ended when that isn't a plain
/// completion.
fn print_turn(turn: &Value) {
    if !turn.is_object() {
        return;
    }
    for reply in turn["replies"].as_array().into_iter().flatten() {
        println!();
        print_message(reply);
    }
    match turn["outcome"].as_str().unwrap_or("?") {
        "completed" => {}
        "awaitingInput" => println!("\nThe agent is waiting for an answer; reply in the app."),
        "timedOut" => eprintln!("Still running; follow it with `halterio sessions log --follow`."),
        other => {
            let reason = turn["reason"].as_str().map(|r| format!(": {r}"));
            eprintln!("The turn ended {other}{}", reason.unwrap_or_default());
        }
    }
}

/// One message as `read_chat` and `log --follow --json` print it
/// (`halterio_mcp::RenderedMessage`).
fn print_message(message: &Value) {
    let who = match message["role"].as_str() {
        Some("user") => "You",
        Some("assistant") => "Agent",
        _ => "Halterio",
    };
    let at = message["createdAt"]
        .as_i64()
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map(|at| {
            at.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default();
    let mut header = format!("── {who} · {at}");
    if message["status"] == "aborted" {
        header.push_str(" · stopped");
    }
    println!("{header}");
    if let Some(reasoning) = message["reasoning"].as_str() {
        for line in reasoning.lines() {
            println!("  ┊ {line}");
        }
    }
    if let Some(text) = message["text"].as_str().filter(|t| !t.is_empty()) {
        println!("{text}");
    }
    let lines = |key: &str| message[key].as_array().cloned().unwrap_or_default();
    for tool in lines("tools") {
        println!("  · {}", tool.as_str().unwrap_or_default());
    }
    for error in lines("errors") {
        println!("  ! {}", error.as_str().unwrap_or_default());
    }
    if !message["pendingInput"].is_null() {
        println!("  ? waiting for an answer");
    }
    println!();
}

/// `log --follow`: the newest `limit` finished messages, then each message
/// as it finishes, until the stream is stopped. A message still streaming is
/// printed once it's done, and early once per question it's blocked on
/// (see `follow_key`). The stream ending (the engine moving the session
/// at a lifecycle boundary) resubscribes, as the app does.
async fn follow_log(
    halterio: &Halterio,
    chat: &halterio_proto::Chat,
    limit: usize,
    options: RenderOptions,
    json: bool,
) -> anyhow::Result<()> {
    let mut printed: HashSet<String> = HashSet::new();
    let mut first = true;
    loop {
        let mut rx = halterio
            .subscribe(
                methods::WATCH_DOC_MESSAGES,
                json!({ "chatId": chat.id, "targetDeviceId": chat.device_id }),
            )
            .await?;
        let mut entries = Vec::new();
        while let Some(item) = rx.recv().await {
            let frame: TranscriptFrame = serde_json::from_value(item)?;
            apply_transcript_frame(&mut entries, frame).map_err(|e| anyhow::anyhow!("{e}"))?;
            let rendered = render_entries(&entries, options);
            let skip = if std::mem::take(&mut first) {
                rendered.len().saturating_sub(limit)
            } else {
                0
            };
            for (index, message) in rendered.into_iter().enumerate() {
                let Some(key) = follow_key(&message) else {
                    continue;
                };
                if !printed.insert(key) || index < skip {
                    continue;
                }
                let message = serde_json::to_value(&message)?;
                if json {
                    println!("{message}");
                } else {
                    print_message(&message);
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

/// When `log --follow` prints a message: once it's finished, keyed by its id,
/// and also while it's still streaming if the agent is blocked on a question
/// (an assistant entry stays streaming for the whole turn, the wait for an
/// answer included), keyed by its id and the question's request id so each
/// question prints once. A streaming message with no question isn't printed.
fn follow_key(message: &halterio_mcp::RenderedMessage) -> Option<String> {
    if message.status != Some(MessageStatus::Streaming) {
        return Some(message.id.clone());
    }
    let pending = message.pending_input.as_ref()?;
    let request = pending["requestId"].as_str().unwrap_or_default();
    Some(format!("{}?{request}", message.id))
}

fn ago(at: chrono::DateTime<chrono::Utc>) -> String {
    let secs = (chrono::Utc::now() - at).num_seconds().max(0);
    match secs {
        0..60 => "just now".into(),
        60..3600 => format!("{}m ago", secs / 60),
        3600..86400 => format!("{}h ago", secs / 3600),
        _ => format!("{}d ago", secs / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Cli {
        #[command(subcommand)]
        command: SessionsCommand,
    }

    fn parse(args: &[&str]) -> SessionsCommand {
        Cli::try_parse_from(std::iter::once("sessions").chain(args.iter().copied()))
            .unwrap_or_else(|e| panic!("{args:?}: {e}"))
            .command
    }

    fn no_wait() -> WaitArgs {
        WaitArgs {
            wait: false,
            timeout: 600,
        }
    }

    #[test]
    fn new_takes_the_prompt_as_words_after_a_bare_worktree_flag() {
        let parsed = parse(&[
            "new",
            "--project",
            "coral",
            "--agent",
            "claude",
            "--worktree",
            "fix",
            "the",
            "login",
        ]);
        let SessionsCommand::New {
            project,
            agent,
            worktree,
            base,
            prompt,
            ..
        } = parsed
        else {
            panic!("not new");
        };
        assert_eq!(project.as_deref(), Some("coral"));
        assert_eq!(agent.as_deref(), Some("claude"));
        assert!(worktree);
        assert_eq!(base, None);
        assert_eq!(prompt, ["fix", "the", "login"]);

        let SessionsCommand::New { worktree, base, .. } =
            parse(&["new", "--worktree", "--base", "main", "go"])
        else {
            panic!("not new");
        };
        assert!(worktree);
        assert_eq!(base.as_deref(), Some("main"));
        // A base without a worktree is a mistake, not a silent no-op.
        let usage = Cli::try_parse_from(["sessions", "new", "--base", "main", "go"])
            .err()
            .unwrap();
        assert_eq!(
            usage.kind(),
            clap::error::ErrorKind::MissingRequiredArgument
        );
    }

    #[test]
    fn new_always_asks_for_a_standalone_session_with_the_app_s_names() {
        let wait = WaitArgs {
            wait: true,
            timeout: 99_999,
        };
        let args = new_args(NewArgs {
            project: Some("coral".into()),
            device: None,
            agent: Some("claude".into()),
            model: Some("claude-haiku-4-5".into()),
            worktree: Some("HEAD".into()),
            title: Some("  ".into()),
            prompt: Some("go".into()),
            wait: &wait,
        });
        assert_eq!(
            args,
            json!({
                "kind": "chat",
                "project": "coral",
                "harness": "claude-code",
                "model": "claude-haiku-4-5",
                "worktree": { "base": "HEAD" },
                "prompt": "go",
                "wait": true,
                "timeout_secs": 3600,
            })
        );
        let bare = new_args(NewArgs {
            project: None,
            device: None,
            agent: Some("codex".into()),
            model: None,
            worktree: None,
            title: None,
            prompt: None,
            wait: &no_wait(),
        });
        assert_eq!(bare, json!({ "kind": "chat", "harness": "codex" }));
    }

    #[test]
    fn send_needs_text_and_passes_the_wait() {
        let usage = Cli::try_parse_from(["sessions", "send", "abc"])
            .err()
            .unwrap();
        assert_eq!(
            usage.kind(),
            clap::error::ErrorKind::MissingRequiredArgument
        );
        assert_eq!(
            parse(&[
                "send",
                "Fix login",
                "--wait",
                "--timeout",
                "5",
                "hello",
                "there"
            ]),
            SessionsCommand::Send {
                session: "Fix login".into(),
                wait: WaitArgs {
                    wait: true,
                    timeout: 5
                },
                json: false,
                text: vec!["hello".into(), "there".into()],
            }
        );
        assert_eq!(
            send_args("abc", "hi", &no_wait()),
            json!({ "chat": "abc", "text": "hi" })
        );
    }

    #[test]
    fn list_states_use_kebab_case_and_fetch_everything_before_filtering() {
        let SessionsCommand::List { state, .. } = parse(&["list", "--state", "awaiting-input"])
        else {
            panic!("not list");
        };
        assert_eq!(state, Some(State::AwaitingInput));
        assert_eq!(list_args(None, None, state, false, 3)["limit"], json!(500));
        assert_eq!(list_args(None, None, None, false, 3)["limit"], json!(3));

        let mut listed = json!({
            "total": 3,
            "chats": [
                { "id": "a", "status": "awaitingInput" },
                { "id": "b", "status": "idle" },
                { "id": "c", "status": "awaitingInput" },
            ]
        });
        filter_state(&mut listed, State::AwaitingInput, 1);
        assert_eq!(listed["total"], json!(2));
        assert_eq!(
            listed["chats"],
            json!([{ "id": "a", "status": "awaitingInput" }])
        );
    }

    #[test]
    fn log_parses_follow_and_limit() {
        assert_eq!(
            parse(&["log", "abcd", "-f", "--limit", "5", "--json"]),
            SessionsCommand::Log {
                session: "abcd".into(),
                limit: 5,
                follow: true,
                reasoning: false,
                json: true,
            }
        );
    }

    #[test]
    fn a_waited_turn_sets_the_exit_status() {
        assert_eq!(turn_exit_code(&json!({ "chatId": "a" })), None);
        for (outcome, code) in [
            ("completed", None),
            ("awaitingInput", None),
            ("timedOut", Some(TIMED_OUT_EXIT)),
            ("errored", Some(1)),
            ("rejected", Some(1)),
            ("interrupted", Some(1)),
        ] {
            assert_eq!(
                turn_exit_code(&json!({ "turn": { "outcome": outcome } })),
                code,
                "{outcome}"
            );
        }
    }

    #[test]
    fn tool_errors_point_at_the_commands() {
        assert_eq!(
            cli_words("no chat matches \"x\" (id, id prefix, or exact title); try list_chats"),
            "no chat matches \"x\" (id, id prefix, or exact title); see `halterio sessions list`"
        );
        assert_eq!(
            cli_words(
                "harness codex is not available on device d (see list_harnesses with device)"
            ),
            "harness codex is not available on device d"
        );
    }

    #[test]
    fn words_join_and_blank_text_is_none() {
        assert_eq!(
            text_arg(&["a".into(), "b".into()]).unwrap().as_deref(),
            Some("a b")
        );
        assert_eq!(text_arg(&["  ".into()]).unwrap(), None);
        assert_eq!(text_arg(&[]).unwrap(), None);
    }

    #[test]
    fn follow_prints_a_streaming_message_once_per_question_and_a_finished_one_once() {
        let message = |status, pending: Option<Value>| halterio_mcp::RenderedMessage {
            id: "m1".into(),
            role: halterio_doc::MessageRole::Assistant,
            created_at: 0,
            created_at_iso: String::new(),
            device_id: "d".into(),
            status: Some(status),
            text: "Which branch?".into(),
            reasoning: None,
            tools: Vec::new(),
            pending_input: pending,
            errors: Vec::new(),
            result: None,
        };
        assert_eq!(follow_key(&message(MessageStatus::Streaming, None)), None);
        let asking = message(
            MessageStatus::Streaming,
            Some(json!({ "requestId": "r1", "questions": [] })),
        );
        assert_eq!(follow_key(&asking).as_deref(), Some("m1?r1"));
        let asking_again = message(
            MessageStatus::Streaming,
            Some(json!({ "requestId": "r2", "questions": [] })),
        );
        assert_eq!(follow_key(&asking_again).as_deref(), Some("m1?r2"));
        assert_eq!(
            follow_key(&message(MessageStatus::Complete, None)).as_deref(),
            Some("m1")
        );
    }
}
