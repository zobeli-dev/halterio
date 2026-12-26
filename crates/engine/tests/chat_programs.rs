//! A session's programs (DAN-113, docs/design/agent-terminals.md) through the
//! engine's RPC and the Halterio MCP: a real PTY, `/bin/sh`.
#![cfg(unix)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_mcp::{Halterio, Origin, Tools};
use halterio_proto::{
    ChatConfig, ChatProgram, ChatProgramOutput, ChatProgramState, ChatProgramsSnapshot, HarnessId,
    SandboxLevel,
};
use halterio_rpc::{RpcClient, memory_client, methods};
use serde_json::{Value, json};

fn assemble(path: &std::path::Path) -> EngineCore {
    EngineCore::assemble(
        path,
        Arc::new(HarnessRegistry::new()),
        HarnessId::Mock,
        None,
    )
    .unwrap()
}

fn config(sandbox: SandboxLevel) -> ChatConfig {
    ChatConfig {
        harness: HarnessId::Mock,
        model: None,
        reasoning: None,
        model_options: Default::default(),
        sandbox,
        account: None,
    }
}

struct Rig {
    _temp: tempfile::TempDir,
    folder: std::path::PathBuf,
    core: EngineCore,
    client: RpcClient,
}

impl Rig {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("work");
        std::fs::create_dir_all(folder.join("sub")).unwrap();
        let folder = folder.canonicalize().unwrap();
        let core = assemble(&temp.path().join("data"));
        let client = memory_client(core.rpc_service());
        let rig = Self {
            _temp: temp,
            folder,
            core,
            client,
        };
        rig.chat("chat", SandboxLevel::DangerFullAccess);
        rig
    }

    fn chat(&self, id: &str, sandbox: SandboxLevel) {
        self.core
            .workspace
            .create_chat(
                id,
                None,
                Some(&self.core.device_id),
                Some(config(sandbox)),
                Some(self.folder.display().to_string()),
            )
            .unwrap();
    }

    fn agent(&self, chat: &str) -> Tools {
        let origin = Origin {
            chat_id: Some(chat.into()),
            device_id: None,
        };
        Tools::new(Arc::new(Halterio::with_client(
            memory_client(self.core.rpc_service()),
            origin,
        )))
    }

    async fn run(&self, chat: &str, command: &str, name: &str) -> ChatProgram {
        let value = self
            .client
            .call(
                methods::RUN_CHAT_PROGRAM,
                json!({ "chatId": chat, "command": command, "name": name, "shell": "/bin/sh" }),
            )
            .await
            .unwrap();
        serde_json::from_value(value).unwrap()
    }

    async fn read(&self, params: Value) -> ChatProgramOutput {
        let value = self
            .client
            .call(methods::READ_CHAT_PROGRAM_OUTPUT, params)
            .await
            .unwrap();
        serde_json::from_value(value).unwrap()
    }
}

/// The next snapshot `pick` accepts, within ten seconds.
async fn snapshot_where(
    watch: &mut tokio::sync::mpsc::Receiver<Value>,
    pick: impl Fn(&ChatProgramsSnapshot) -> bool,
) -> ChatProgramsSnapshot {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let item = watch.recv().await.expect("the watch stays open");
            let snapshot: ChatProgramsSnapshot = serde_json::from_value(item).unwrap();
            if pick(&snapshot) {
                return snapshot;
            }
        }
    })
    .await
    .expect("the snapshot arrives")
}

fn alive(pid: i32) -> bool {
    // Signal 0: whether the process exists (a zombie counts until reaped).
    unsafe { libc::kill(pid, 0) == 0 }
}

#[tokio::test]
async fn a_program_runs_is_read_and_stopped_with_everything_it_started() {
    let rig = Rig::new();
    let mut watch = rig
        .client
        .subscribe(methods::WATCH_CHAT_PROGRAMS, json!({ "chatId": "chat" }))
        .await
        .unwrap();
    let empty = snapshot_where(&mut watch, |_| true).await;
    assert!(empty.programs.is_empty(), "a snapshot at once");

    let pid_file = rig.folder.join("sleep.pid");
    let command = format!(
        "printf 'one\\n'; sleep 0.2; printf 'ready on :4200\\n'; sleep 30 & echo $! > {}; wait",
        pid_file.display()
    );
    let program = rig.run("chat", &command, "web").await;
    assert_eq!(program.name, "web");
    assert_eq!(program.state, ChatProgramState::Running);
    assert_eq!(program.cwd, rig.folder.display().to_string());
    assert_eq!(program.shell, "sh");
    let id = program.terminal_id.clone();
    let listed = snapshot_where(&mut watch, |s| s.programs.len() == 1).await;
    assert_eq!(listed.programs[0].terminal_id, id);

    let ready = rig
        .read(json!({ "terminalId": id, "waitFor": "ready", "timeoutMs": 10_000 }))
        .await;
    assert_eq!(ready.matched, Some(true), "{ready:?}");
    assert!(ready.output.contains("ready on :4200"), "{ready:?}");
    assert!(
        ready.output.starts_with("$ printf 'one"),
        "the echo comes first: {ready:?}"
    );
    let lines: Vec<&str> = ready.output.lines().collect();
    assert_eq!(
        &lines[1..],
        ["one", "ready on :4200"],
        "plain text, no noise: {ready:?}"
    );

    // By offset: from the start, then nothing new.
    let all = rig.read(json!({ "terminalId": id, "offset": 0 })).await;
    assert_eq!(all.output, ready.output);
    let none = rig
        .read(json!({ "terminalId": id, "offset": all.next_offset }))
        .await;
    assert_eq!(none.output, "");
    assert_eq!(none.next_offset, all.next_offset);
    let tail = rig
        .read(json!({ "terminalId": id, "offset": all.next_offset - 15 }))
        .await;
    assert_eq!(tail.output, "ready on :4200\n");
    // A wait that times out says so.
    let missed = rig
        .read(json!({ "terminalId": id, "waitFor": "never", "timeoutMs": 300 }))
        .await;
    assert_eq!(missed.matched, Some(false));

    let sleep_pid: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(alive(sleep_pid));

    let stopped: ChatProgram = serde_json::from_value(
        rig.client
            .call(methods::STOP_CHAT_PROGRAM, json!({ "terminalId": id }))
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(stopped.state, ChatProgramState::Stopped);
    let snapshot = snapshot_where(&mut watch, |s| {
        s.programs
            .first()
            .is_some_and(|p| p.state == ChatProgramState::Stopped)
    })
    .await;
    assert!(snapshot.programs[0].ended_at.is_some());
    let deadline = Instant::now() + Duration::from_secs(5);
    while alive(sleep_pid) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!alive(sleep_pid), "the child it started is gone too");
    let after = rig.read(json!({ "terminalId": id, "offset": 0 })).await;
    assert!(
        after.output.contains("ready on :4200"),
        "output stays readable"
    );
    assert_eq!(after.program.state, ChatProgramState::Stopped);
    // Stopping an ended program changes nothing.
    rig.client
        .call(methods::STOP_CHAT_PROGRAM, json!({ "terminalId": id }))
        .await
        .unwrap();

    rig.client
        .call(
            methods::CLOSE_TERMINAL,
            json!({ "terminalId": id, "id": id }),
        )
        .await
        .unwrap();
    snapshot_where(&mut watch, |s| s.programs.is_empty()).await;
}

#[tokio::test]
async fn a_failing_program_ends_with_its_exit_code() {
    let rig = Rig::new();
    let program = rig.run("chat", "echo oops >&2; exit 3", "fails").await;
    let out = rig
        .read(json!({ "terminalId": program.terminal_id, "timeoutMs": 10_000 }))
        .await;
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut out = out;
    while out.program.is_running() && Instant::now() < deadline {
        out = rig
            .read(json!({ "terminalId": program.terminal_id, "timeoutMs": 2_000 }))
            .await;
    }
    assert_eq!(out.program.state, ChatProgramState::Exited, "{out:?}");
    assert_eq!(out.program.exit_code, Some(3));
    assert!(out.output.contains("oops"), "{out:?}");
}

/// IPC as the engine serves it to agents: `(url, the agent token)`. Calls
/// on that token are `Caller::Agent`, held to `agent_scope` and the gate.
async fn serve_agents(core: &EngineCore) -> (String, String) {
    let full = halterio_rpc::ipc_auth::generate_proving_token().unwrap();
    let agent = halterio_rpc::ipc_auth::generate_proving_token().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let service: Arc<dyn halterio_rpc::RpcService> = core.rpc_service();
    tokio::spawn(halterio_rpc::serve_ws_listener_scoped(
        listener,
        service,
        full,
        Some(agent.clone()),
    ));
    (url, agent)
}

/// The tools an agent in `chat` gets through its own token.
async fn agent_over_ipc(url: &str, token: &str, chat: &str) -> Tools {
    let client = halterio_rpc::connect_ws(url, Some(token)).await.unwrap();
    let origin = Origin {
        chat_id: Some(chat.into()),
        device_id: None,
    };
    Tools::new(Arc::new(Halterio::with_client(client, origin)))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_reaches_only_its_own_sessions_programs() {
    let rig = Rig::new();
    rig.chat("other", SandboxLevel::DangerFullAccess);
    let (url, token) = serve_agents(&rig.core).await;
    let mine = agent_over_ipc(&url, &token, "chat").await;
    let theirs = agent_over_ipc(&url, &token, "other").await;
    let names =
        |tools: Vec<halterio_mcp::ToolDef>| tools.iter().map(|t| t.name).collect::<Vec<_>>();
    assert_eq!(
        names(mine.program_list().await),
        [
            "terminal_run",
            "terminal_output",
            "terminal_stop",
            "terminal_list"
        ]
    );

    let run = mine
        .call(
            "terminal_run",
            json!({ "command": "printf 'up\\n'; sleep 30", "name": "api", "shell": "/bin/sh",
                    "wait_for": "up", "wait_secs": 10, "env": { "SECRET_TOKEN": "s3" } }),
        )
        .await
        .unwrap();
    assert_eq!(run["matched"], true, "{run}");
    assert_eq!(run["state"], "running");
    let id = run["terminal"].as_str().unwrap().to_owned();
    assert!(run["next"].as_str().unwrap().contains("terminal_output"));

    // By name, from its own session.
    let listed = mine.call("terminal_list", json!({})).await.unwrap();
    assert_eq!(listed["programs"][0]["name"], "api");
    let output = mine
        .call("terminal_output", json!({ "terminal": "api" }))
        .await
        .unwrap();
    assert!(
        output["output"].as_str().unwrap().contains("up"),
        "{output}"
    );

    // Another session's agent neither finds nor reads nor stops it.
    let error = theirs
        .call("terminal_output", json!({ "terminal": id }))
        .await
        .unwrap_err();
    assert!(error.contains("no program"), "{error}");
    let other_client = halterio_rpc::connect_ws(&url, Some(&token)).await.unwrap();
    let error = other_client
        .call(
            methods::STOP_CHAT_PROGRAM,
            json!({ "terminalId": id, "agentOrigin": { "chatId": "other" } }),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("another session"), "{error}");
    let error = other_client
        .call(
            methods::READ_CHAT_PROGRAM_OUTPUT,
            json!({ "terminalId": id, "chatId": "chat", "agentOrigin": { "chatId": "other" } }),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("its own session"), "{error}");

    let stopped = mine
        .call("terminal_stop", json!({ "terminal": "api" }))
        .await
        .unwrap();
    assert_eq!(stopped["state"], "stopped");
}

#[tokio::test]
async fn a_session_runs_at_most_eight_programs() {
    let rig = Rig::new();
    for n in 0..8 {
        rig.run("chat", "sleep 30", &format!("p{n}")).await;
    }
    let error = rig
        .client
        .call(
            methods::RUN_CHAT_PROGRAM,
            json!({ "chatId": "chat", "command": "sleep 30", "shell": "/bin/sh" }),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("terminal_stop"), "{error}");
    // Another session has its own eight.
    rig.chat("other", SandboxLevel::DangerFullAccess);
    rig.run("other", "sleep 30", "x").await;
    rig.core.terminals.shutdown();
}

#[tokio::test]
async fn a_session_held_to_its_sandbox_gets_no_programs() {
    let rig = Rig::new();
    rig.chat("held", SandboxLevel::ReadOnly);
    let error = rig
        .client
        .call(
            methods::RUN_CHAT_PROGRAM,
            json!({ "chatId": "held", "command": "sleep 30", "shell": "/bin/sh" }),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("Read only"), "{error}");
    assert!(rig.agent("held").program_list().await.is_empty());
    let tools = rig
        .client
        .call(methods::CHAT_PROGRAM_TOOLS, json!({ "chatId": "held" }))
        .await
        .unwrap();
    assert_eq!(tools["available"], false);
    assert!(tools["reason"].as_str().unwrap().contains("sandbox"));
    // A human `halterio mcp`, with no chat, gets none either.
    let nobody = Tools::new(Arc::new(Halterio::with_client(
        memory_client(rig.core.rpc_service()),
        Origin::default(),
    )));
    assert!(nobody.program_list().await.is_empty());
}

#[tokio::test]
async fn a_cwd_must_be_inside_the_sessions_folder() {
    let rig = Rig::new();
    let program: ChatProgram = serde_json::from_value(
        rig.client
            .call(
                methods::RUN_CHAT_PROGRAM,
                json!({ "chatId": "chat", "command": "pwd; echo $HALTERIO_STARTED_BY_CHAT",
                        "cwd": "sub", "shell": "/bin/sh" }),
            )
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(program.cwd, rig.folder.join("sub").display().to_string());
    let mut out = rig
        .read(json!({ "terminalId": program.terminal_id, "timeoutMs": 5_000 }))
        .await;
    let deadline = Instant::now() + Duration::from_secs(10);
    while out.program.is_running() && Instant::now() < deadline {
        out = rig
            .read(json!({ "terminalId": program.terminal_id, "timeoutMs": 2_000 }))
            .await;
    }
    assert!(out.output.contains("/sub\n"), "{out:?}");
    assert!(out.output.contains("chat\n"), "{out:?}");
    for cwd in ["..", "/", "missing"] {
        let error = rig
            .client
            .call(
                methods::RUN_CHAT_PROGRAM,
                json!({ "chatId": "chat", "command": "pwd", "cwd": cwd, "shell": "/bin/sh" }),
            )
            .await
            .unwrap_err();
        assert!(!error.to_string().is_empty(), "{cwd}");
    }
}

#[tokio::test]
async fn archiving_the_session_ends_its_programs() {
    let rig = Rig::new();
    let mut watch = rig
        .client
        .subscribe(methods::WATCH_CHAT_PROGRAMS, json!({ "chatId": "chat" }))
        .await
        .unwrap();
    let program = rig.run("chat", "sleep 30", "sleeper").await;
    snapshot_where(&mut watch, |s| s.programs.len() == 1).await;
    rig.core.workspace.set_chat_archived("chat", true).unwrap();
    snapshot_where(&mut watch, |s| s.programs.is_empty()).await;
    let gone = rig
        .client
        .call(
            methods::READ_CHAT_PROGRAM_OUTPUT,
            json!({ "terminalId": program.terminal_id }),
        )
        .await;
    assert!(gone.is_err(), "its terminal is closed: {gone:?}");
}

fn git(dir: &std::path::Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// On Windows a running process keeps its folder locked, so a worktree's
/// programs end before the worktree goes; the hook is the same everywhere.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removing_a_worktree_ends_the_programs_running_in_it() {
    let rig = Rig::new();
    git(&rig.folder, &["init", "-q", "-b", "main"]);
    git(&rig.folder, &["config", "user.email", "test@example.com"]);
    git(&rig.folder, &["config", "user.name", "Test"]);
    git(
        &rig.folder,
        &["commit", "-q", "--allow-empty", "-m", "start"],
    );
    let worktree = rig
        .core
        .repos
        .create_worktree(&rig.folder, "main")
        .await
        .unwrap();
    let worktree_path = std::path::PathBuf::from(&worktree.path)
        .canonicalize()
        .unwrap();
    rig.core
        .workspace
        .create_chat(
            "in-worktree",
            None,
            Some(&rig.core.device_id),
            Some(config(SandboxLevel::DangerFullAccess)),
            Some(worktree_path.display().to_string()),
        )
        .unwrap();
    let mut inside = rig
        .client
        .subscribe(
            methods::WATCH_CHAT_PROGRAMS,
            json!({ "chatId": "in-worktree" }),
        )
        .await
        .unwrap();
    let mut outside = rig
        .client
        .subscribe(methods::WATCH_CHAT_PROGRAMS, json!({ "chatId": "chat" }))
        .await
        .unwrap();
    rig.run("in-worktree", "sleep 30", "in the worktree").await;
    let kept = rig.run("chat", "sleep 30", "in the project").await;
    snapshot_where(&mut inside, |s| s.programs.len() == 1).await;
    snapshot_where(&mut outside, |s| s.programs.len() == 1).await;

    rig.core
        .repos
        .delete_worktree(&rig.folder, &worktree_path)
        .await
        .unwrap();

    snapshot_where(&mut inside, |s| s.programs.is_empty()).await;
    assert!(!worktree_path.exists(), "the worktree is removed");
    // The project's own program is not in the worktree: it keeps running.
    let still = rig.read(json!({ "terminalId": kept.terminal_id })).await;
    assert_eq!(still.program.state, ChatProgramState::Running);
    rig.client
        .call(
            methods::STOP_CHAT_PROGRAM,
            json!({ "terminalId": kept.terminal_id }),
        )
        .await
        .unwrap();
}
