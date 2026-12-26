//! `halterio sessions …` (IM22) against a real `halterio headless` on a temp
//! data dir: start a session in a project, send to it, list it, read its
//! log, follow it while another send lands, and the errors a script sees.
//! The JSON output is the contract these check.
//!
//! The agent is a stand-in Claude Code (`CLAUDE_CODE_EXECUTABLE`) that
//! answers every message with "Stub reply N.": the Mock agent can't be
//! switched on outside the dev rig, and agents (so `create_chat`) are never
//! offered it.
#![cfg(unix)]

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const REPLY: &str = "Stub reply";

/// Claude Code's stream-json conversation, as little of it as a turn needs:
/// control requests are answered, each user message gets one reply and a
/// result, and the process stays up between turns like the real CLI.
const STUB_CLAUDE: &str = r#"#!/bin/sh
case " $* " in *" --version "*) echo "2.1.300 (Claude Code)"; exit 0 ;; esac
n=0
while read -r line; do
  case "$line" in
    *'"type":"control_request"'*)
      rid=$(printf '%s\n' "$line" | sed 's/.*"request_id":"\([^"]*\)".*/\1/')
      printf '%s\n' "{\"type\":\"control_response\",\"response\":{\"subtype\":\"success\",\"request_id\":\"$rid\",\"response\":{}}}"
      ;;
    *'"type":"user"'*)
      n=$((n+1))
      printf '%s\n' '{"type":"system","subtype":"init","model":"claude-stub","tools":[],"cwd":"/tmp","session_id":"sess-stub"}'
      # Replayed (`--replay-user-messages`): marks which turn the output is.
      printf '%s\n' "$line"
      printf '%s\n' "{\"type\":\"stream_event\",\"parent_tool_use_id\":null,\"event\":{\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"Stub reply $n.\"}}}"
      printf '%s\n' "{\"type\":\"assistant\",\"parent_tool_use_id\":null,\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"Stub reply $n.\"}]}}"
      printf '%s\n' '{"type":"result","subtype":"success","result":"ok","errors":[],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-stub"}'
      ;;
  esac
done
"#;

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

struct Engine {
    child: Child,
    dir: tempfile::TempDir,
    port: u16,
    runtime: tokio::runtime::Runtime,
}

impl Engine {
    fn start() -> Engine {
        let dir = tempfile::tempdir().unwrap();
        let port = free_port();
        let claude = dir.path().join("claude");
        std::fs::write(&claude, STUB_CLAUDE).unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_halterio"))
            .arg("headless")
            .env("HALTERIO_DATA_DIR", dir.path().join("data"))
            .env("HALTERIO_IPC_PORT", port.to_string())
            .env("HALTERIO_WORKTREES_DIR", dir.path().join("worktrees"))
            // Development auth with no bearer: an offline runtime.
            .env("HALTERIO_WORKOS_CLIENT_ID", "")
            .env_remove("HALTERIO_EDGE_TOKEN")
            .env("HALTERIO_EDGE_URL", "http://127.0.0.1:1")
            .env("HALTERIO_DISABLE_NOTIFICATIONS", "1")
            .env("HALTERIO_AUTO_UPDATE", "0")
            .env("CLAUDE_CODE_EXECUTABLE", &claude)
            .env("HALTERIO_NO_LOGIN_SHELL", "1")
            .env("HOME", &home)
            .stdin(Stdio::null())
            .spawn()
            .expect("start halterio headless");
        let engine = Engine {
            child,
            dir,
            port,
            runtime: tokio::runtime::Runtime::new().unwrap(),
        };
        let deadline = Instant::now() + Duration::from_secs(90);
        while engine.cli(&["sessions", "list", "--json"]).status.code() != Some(0) {
            assert!(Instant::now() < deadline, "the engine never served IPC");
            std::thread::sleep(Duration::from_millis(200));
        }
        engine
    }

    fn data_dir(&self) -> std::path::PathBuf {
        self.dir.path().join("data")
    }

    fn rpc(&self, method: &str, params: Value) -> Value {
        self.runtime.block_on(async {
            let client = halterio_rpc::connect_ipc(self.port, Some(&self.data_dir()))
                .await
                .expect("dial the engine");
            client.call(method, params).await.expect(method)
        })
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_halterio"));
        command
            .args(args)
            .env("HALTERIO_DATA_DIR", self.data_dir())
            .env("HALTERIO_IPC_PORT", self.port.to_string())
            .env_remove("HALTERIO_IPC_TOKEN")
            .env_remove("HALTERIO_IPC_TOKEN_FILE")
            // Run as a person at a terminal, not from inside a session.
            .env_remove("HALTERIO_CHAT_ID")
            .env_remove("HALTERIO_DEVICE_ID")
            .stdin(Stdio::null());
        command
    }

    fn cli(&self, args: &[&str]) -> Output {
        self.command(args).output().expect("run halterio")
    }

    fn json(&self, args: &[&str]) -> Value {
        let mut args = args.to_vec();
        args.push("--json");
        let out = self.cli(&args);
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(
            out.status.success(),
            "halterio {args:?} failed ({:?}): {}\n{stdout}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{args:?}: {e}: {stdout}"))
    }

    fn fails(&self, args: &[&str]) -> String {
        let out = self.cli(args);
        assert!(!out.status.success(), "halterio {args:?} succeeded");
        String::from_utf8_lossy(&out.stderr).into_owned()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let stopped = self.runtime.block_on(async {
            let client = halterio_rpc::connect_ipc(self.port, Some(&self.data_dir())).await?;
            client
                .call(halterio_rpc::methods::STOP_ENGINE, json!({}))
                .await
        });
        if stopped.is_ok() {
            let deadline = Instant::now() + Duration::from_secs(30);
            while Instant::now() < deadline {
                if self.child.try_wait().ok().flatten().is_some() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn git(dir: &std::path::Path, args: &[&str]) {
    let status = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// A git project named `coral` on this engine's computer.
fn project(engine: &Engine) -> std::path::PathBuf {
    let repo = engine.dir.path().join("coral");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("README.md"), "coral\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "init"]);
    let device = engine.rpc(halterio_rpc::methods::LOCAL_DEVICE, json!({}))["deviceId"]
        .as_str()
        .unwrap()
        .to_owned();
    engine.rpc(
        halterio_rpc::methods::MUTATE,
        json!({
            "op": "createSpace",
            "spaceId": "space-coral",
            "deviceId": device,
            "path": repo,
            "gitDetected": true,
        }),
    );
    repo
}

fn replies(result: &Value) -> Vec<String> {
    result["turn"]["replies"]
        .as_array()
        .unwrap_or_else(|| panic!("no replies in {result}"))
        .iter()
        .map(|m| m["text"].as_str().unwrap_or_default().to_owned())
        .collect()
}

#[test]
fn start_send_list_and_read_a_session() {
    let engine = Engine::start();
    let empty = engine.json(&["sessions", "list"]);
    assert_eq!(empty["total"], json!(0), "{empty}");
    project(&engine);

    let created = engine.json(&[
        "sessions",
        "new",
        "--project",
        "coral",
        "--agent",
        "claude",
        "--title",
        "Fix login",
        "--wait",
        "--timeout",
        "60",
        "make",
        "it",
        "work",
    ]);
    let id = created["chatId"].as_str().expect("chatId").to_owned();
    assert_eq!(created["kind"], json!("chat"), "{created}");
    assert_eq!(created["harness"], json!("claude-code"));
    assert_eq!(created["project"]["id"], json!("space-coral"));
    assert_eq!(created["parentChatId"], Value::Null);
    assert_eq!(created["turn"]["outcome"], json!("completed"), "{created}");
    assert!(
        replies(&created).iter().any(|r| r.contains(REPLY)),
        "{created}"
    );

    // Sent by an id prefix; the reply is the second turn's alone.
    let sent = engine.json(&[
        "sessions",
        "send",
        &id[..8],
        "--wait",
        "--timeout",
        "60",
        "and",
        "again",
    ]);
    assert_eq!(sent["chatId"], json!(id));
    assert_eq!(sent["turn"]["outcome"], json!("completed"), "{sent}");
    assert_eq!(replies(&sent).len(), 1, "{sent}");

    let listed = engine.json(&["sessions", "list", "--project", "coral"]);
    assert_eq!(listed["total"], json!(1), "{listed}");
    let row = &listed["chats"][0];
    assert_eq!(row["id"], json!(id));
    assert_eq!(row["title"], json!("Fix login"));
    assert_eq!(row["harness"], json!("claude-code"));
    let status = row["status"].as_str().unwrap().to_owned();
    assert!(["completed", "idle"].contains(&status.as_str()), "{listed}");
    let working = engine.json(&["sessions", "list", "--state", "working"]);
    assert_eq!(working["total"], json!(0), "{working}");
    let same = engine.json(&["sessions", "list", "--state", &kebab(&status)]);
    assert_eq!(same["total"], json!(1), "{same}");

    // By title, as a person would type it.
    let log = engine.json(&["sessions", "log", "fix login"]);
    assert_eq!(log["chatId"], json!(id));
    let messages = log["messages"].as_array().unwrap();
    let roles: Vec<&str> = messages
        .iter()
        .map(|m| m["role"].as_str().unwrap())
        .collect();
    assert_eq!(roles, ["user", "assistant", "user", "assistant"], "{log}");
    assert_eq!(messages[0]["text"], json!("make it work"));
    assert_eq!(messages[2]["text"], json!("and again"));
    let last = engine.json(&["sessions", "log", &id, "--limit", "1"]);
    assert_eq!(last["returned"], json!(1));
    assert_eq!(last["olderRemaining"], json!(3));

    // The text output is for people; it still names what happened.
    let text = String::from_utf8(engine.cli(&["sessions", "log", &id]).stdout).unwrap();
    assert!(
        text.contains("make it work") && text.contains(REPLY),
        "{text}"
    );
    let text = String::from_utf8(engine.cli(&["sessions", "list"]).stdout).unwrap();
    assert!(
        text.contains(&id[..8]) && text.contains("Fix login"),
        "{text}"
    );

    // `log --follow --json`: the newest message, then each new one as it
    // finishes, one JSON object per line.
    let mut follow = engine
        .command(&["sessions", "log", &id, "--follow", "--json", "--limit", "1"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let (lines_tx, lines) = mpsc::channel::<Value>();
    let stdout = follow.stdout.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { return };
            let _ = lines_tx.send(serde_json::from_str(&line).expect("one JSON message per line"));
        }
    });
    let next = || {
        lines
            .recv_timeout(Duration::from_secs(30))
            .expect("a followed message")
    };
    assert_eq!(next()["id"], messages[3]["id"]);
    let third = engine.json(&["sessions", "send", &id, "third"]);
    assert_eq!(third["turn"], Value::Null, "no wait, no turn: {third}");
    let user = next();
    assert_eq!(
        (user["role"].clone(), user["text"].clone()),
        (json!("user"), json!("third"))
    );
    let reply = next();
    assert_eq!(reply["role"], json!("assistant"));
    assert_ne!(reply["status"], json!("streaming"), "{reply}");
    let _ = follow.kill();
    let _ = follow.wait();
}

#[test]
fn a_script_sees_clear_failures() {
    let engine = Engine::start();
    project(&engine);
    let error = engine.fails(&["sessions", "send", "nothing-like-this", "hello"]);
    assert!(error.contains("no chat matches"), "{error}");
    assert!(error.contains("`halterio sessions list`"), "{error}");
    let error = engine.fails(&["sessions", "log", "nothing-like-this", "--follow"]);
    assert!(error.contains("no chat matches"), "{error}");
    assert!(error.contains("`halterio sessions list`"), "{error}");
    assert!(!error.contains("list_chats"), "{error}");
    let error = engine.fails(&["sessions", "new", "--project", "nowhere", "go"]);
    assert!(error.contains("no project matches"), "{error}");
    let error = engine.fails(&["sessions", "new", "--agent", "nope", "go"]);
    assert!(error.contains("unknown harness"), "{error}");
    let error = engine.fails(&["sessions", "new", "--base", "main", "go"]);
    assert!(error.contains("--worktree"), "{error}");
}

#[test]
fn without_an_engine_it_says_so() {
    let out = Command::new(env!("CARGO_BIN_EXE_halterio"))
        .args(["sessions", "list"])
        .env("HALTERIO_DATA_DIR", tempfile::tempdir().unwrap().path())
        .env("HALTERIO_IPC_PORT", free_port().to_string())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!out.status.success());
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(error.contains("is Halterio running?"), "{error}");
}

fn kebab(status: &str) -> String {
    match status {
        "awaitingInput" => "awaiting-input".into(),
        other => other.into(),
    }
}
