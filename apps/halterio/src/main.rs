//! halterio — headed by default; `halterio headless` runs the engine alone. Both start
//! local-only without credentials. `halterio login` and `halterio logout` select the
//! profile used by the next engine start without mutating a live runtime.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod auth_cli;
mod automations_cli;
mod bot_cli;
mod daemon;
mod remote_cli;
mod sessions_cli;
mod transcribe_worker;
mod triage_cli;
mod update_cli;

use clap::{Parser, Subcommand};
use halterio_app::{edge_url_from_env, engine_config_from_env, paths, workos_client_id_from_env};

#[derive(Parser)]
#[command(
    name = "halterio",
    version,
    about = "Multi-device controller for coding agents"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    /// Open a Halterio conversation URL.
    #[arg(value_name = "URL")]
    open_url: Option<String>,
    /// Open without resuming: turns the last run cut off, retries, scheduled
    /// messages, goals and automations wait until you start them. Also
    /// `HALTERIO_NO_RESUME=1`. An engine that already runs isn’t changed.
    #[arg(long)]
    no_resume: bool,
    #[cfg(windows)]
    #[arg(long, hide = true)]
    wait_for_exit: Option<u32>,
}

#[derive(Subcommand)]
enum Command {
    /// Run the engine without a UI (local-only unless a saved session enables sync).
    Headless {
        /// Start without resuming anything the last run left (see
        /// `halterio --help`); `halterio resume` starts it later.
        #[arg(long)]
        no_resume: bool,
    },
    /// The desktop app's background engine (`halterio-engine` where it ships
    /// separately): started by the app, it keeps sessions running with the
    /// app closed.
    #[command(hide = true)]
    Engine,
    /// Sign in and enable sync on the next engine start.
    Login,
    /// Remove the saved session and return to local-only on the next start.
    Logout,
    /// Show workspace mode, optional auth, and engine status.
    Status,
    /// Start the work a boot without resuming left waiting, and take a copied
    /// or moved data folder for this computer’s own.
    Resume,
    /// Live sync introspection from the running engine: per-room connection
    /// state, last pushed-frame/ack ages, rejoin/probe/resync counters.
    Sync,
    /// Cloud sleep handshake: ask the running engine to start no new work.
    /// Exits 0 when quiesced, 75 when busy (a turn in flight, a message
    /// waiting) — the edge then keeps the machine awake.
    #[command(hide = true)]
    Quiesce,
    /// Cloud idle check, read-only: whether the running engine is busy, and
    /// since when it has been idle (no turn, no waiting message, no terminal
    /// activity). `--json` prints `{"busy":…,"idleSinceMs":…}`.
    #[command(hide = true)]
    Idle {
        #[arg(long)]
        json: bool,
    },
    /// Cloud computer: give the running engine its vault identity, for API
    /// keys. Run by the edge with `HALTERIO_VAULT_ENROLL` (a one-time code)
    /// and `HALTERIO_VAULT_EDGE`.
    #[command(hide = true)]
    VaultEnroll,
    #[cfg(target_os = "linux")]
    /// Press (`down`) or release (`up`) the Annotate shortcut in the running
    /// app, or tap it (`toggle`): for desktops without a shortcuts portal.
    Annotate {
        #[arg(value_parser = ["down", "up", "toggle"])]
        action: String,
    },
    /// Serve the Halterio MCP (Model Context Protocol) server on stdin/stdout,
    /// proxying to the running engine's IPC. Agents use it to create, read,
    /// and message chats. Logs go to stderr; stdout is the protocol.
    Mcp,
    /// This device's automations, through the running engine.
    Automations {
        #[command(subcommand)]
        command: automations_cli::AutomationsCommand,
    },
    /// The Halterio bot: hand this computer a task from Linear or GitHub.
    Bot {
        #[command(subcommand)]
        command: bot_cli::BotCommand,
    },
    /// Direct Link: let paired devices control this machine, through the
    /// running engine.
    Remote(remote_cli::RemoteArgs),
    /// Experimental: list, start, message and read sessions through the
    /// running engine. `--json` output is stable; the text output may change.
    Sessions {
        #[command(subcommand)]
        command: sessions_cli::SessionsCommand,
    },
    /// Manage `halterio headless` as a background service (launchd / systemd --user).
    Daemon {
        #[command(subcommand)]
        command: DaemonCommand,
    },
    /// Check for a newer release and apply it (download → verify → swap →
    /// service restart). `--check` only reports (exits 1 when one is available).
    Update {
        #[arg(long)]
        check: bool,
    },
    /// Gather the logs and versions into a folder (redacted, nothing is
    /// uploaded) and start Claude Code or Codex there to find what's wrong
    /// and draft a bug report. Works without a running engine.
    Triage(triage_cli::TriageArgs),
}

#[derive(Subcommand)]
enum DaemonCommand {
    /// Install, enable, and start the service (captures HALTERIO_* env).
    Install,
    /// Stop and remove the service.
    Uninstall,
    /// Start the installed service.
    Start,
    /// Stop the service.
    Stop,
    /// Restart the service.
    Restart,
    /// Show the service manager's view of the daemon.
    Status,
}

fn main() -> anyhow::Result<()> {
    halterio_ui::startup_trace::mark("main");
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--noop-browser")) {
        return Ok(());
    }
    // The engine's transcription worker (phone voice mode): no app startup,
    // no logging to stdout, which is the protocol.
    if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new(transcribe_worker::SUBCOMMAND))
    {
        return transcribe_worker::run();
    }
    #[cfg(windows)]
    attach_parent_console();
    let cli = Cli::parse();
    #[cfg(windows)]
    if let Some(pid) = cli.wait_for_exit {
        halterio_update::windows::wait_for_exit(pid)?;
    } else if matches!(
        &cli.command,
        None | Some(Command::Headless { .. }) | Some(Command::Engine)
    ) {
        halterio_update::windows::cleanup_previous_image();
    }
    let long_running = matches!(&cli.command, None | Some(Command::Headless { .. }));
    let mode = if cli.command.is_some() {
        "headless"
    } else {
        "headed"
    };
    // `halterio mcp` owns stdout for the protocol: a single log line on it
    // would corrupt the JSON-RPC stream, so its diagnostics go to stderr.
    // So does `halterio bot`: the edge reads one verdict line from stdout.
    // The background engine logs on its own (`halterio_app::background`).
    if !matches!(&cli.command, Some(Command::Engine)) {
        halterio_app::init_logging(
            long_running,
            mode,
            matches!(&cli.command, Some(Command::Mcp) | Some(Command::Bot { .. })),
        );
    }
    if long_running {
        halterio_app::long_running_setup();
    }

    if cli.no_resume || matches!(cli.command, Some(Command::Headless { no_resume: true })) {
        halterio_engine::boot_hold::ask(&engine_config_from_env().data_dir);
    }

    match cli.command {
        Some(Command::Headless { .. }) => {
            let runtime = tokio::runtime::Runtime::new()?;
            runtime.block_on(async {
                let engine = halterio_engine::Engine::new(engine_config_from_env());
                engine.run().await
            })
        }
        Some(Command::Login) => {
            let runtime = tokio::runtime::Runtime::new()?;
            runtime.block_on(auth_cli::login(engine_config_from_env()))
        }
        Some(Command::Logout) => {
            let runtime = tokio::runtime::Runtime::new()?;
            runtime.block_on(auth_cli::logout(engine_config_from_env()))
        }
        Some(Command::Status) => {
            let runtime = tokio::runtime::Runtime::new()?;
            runtime.block_on(auth_cli::status(engine_config_from_env()))
        }
        Some(Command::Resume) => {
            let runtime = tokio::runtime::Runtime::new()?;
            runtime.block_on(auth_cli::resume(engine_config_from_env()))
        }
        Some(Command::Sync) => {
            let runtime = tokio::runtime::Runtime::new()?;
            let config = engine_config_from_env();
            runtime.block_on(sync_cli(config.ipc_port, &config.data_dir))
        }
        Some(Command::Quiesce) => {
            let runtime = tokio::runtime::Runtime::new()?;
            let config = engine_config_from_env();
            runtime.block_on(quiesce_cli(config.ipc_port, &config.data_dir))
        }
        Some(Command::Idle { json }) => {
            let runtime = tokio::runtime::Runtime::new()?;
            let config = engine_config_from_env();
            runtime.block_on(idle_cli(config.ipc_port, &config.data_dir, json))
        }
        Some(Command::VaultEnroll) => {
            let runtime = tokio::runtime::Runtime::new()?;
            let config = engine_config_from_env();
            runtime.block_on(vault_enroll_cli(config.ipc_port, &config.data_dir))
        }
        Some(Command::Automations { command }) => {
            let runtime = tokio::runtime::Runtime::new()?;
            let config = engine_config_from_env();
            runtime.block_on(automations_cli::run(
                config.ipc_port,
                &config.data_dir,
                command,
            ))
        }
        Some(Command::Bot { command }) => {
            let runtime = tokio::runtime::Runtime::new()?;
            let config = engine_config_from_env();
            runtime.block_on(bot_cli::run(config.ipc_port, &config.data_dir, command))
        }
        Some(Command::Sessions { command }) => {
            let runtime = tokio::runtime::Runtime::new()?;
            let config = engine_config_from_env();
            runtime.block_on(sessions_cli::run(
                config.ipc_port,
                &config.data_dir,
                command,
            ))
        }
        Some(Command::Remote(args)) => {
            let runtime = tokio::runtime::Runtime::new()?;
            let config = engine_config_from_env();
            runtime.block_on(remote_cli::run(config.ipc_port, &config.data_dir, args))
        }
        Some(Command::Mcp) => halterio_app::run_mcp(),
        Some(Command::Engine) => halterio_app::background::run(),
        #[cfg(target_os = "linux")]
        Some(Command::Annotate { action }) => {
            halterio_ui::annotate::request_running(&engine_config_from_env().data_dir, &action)
        }
        Some(Command::Update { check }) => {
            let runtime = tokio::runtime::Runtime::new()?;
            runtime.block_on(update_cli::update(&edge_url_from_env(), check))
        }
        Some(Command::Triage(args)) => triage_cli::run(&engine_config_from_env().data_dir, args),
        Some(Command::Daemon { command }) => match command {
            DaemonCommand::Install => daemon::install(&engine_config_from_env().data_dir),
            DaemonCommand::Uninstall => daemon::uninstall(),
            DaemonCommand::Start => daemon::start(),
            DaemonCommand::Stop => daemon::stop(),
            DaemonCommand::Restart => daemon::restart(),
            DaemonCommand::Status => daemon::status(),
        },
        None => {
            let edge_token = std::env::var("HALTERIO_EDGE_TOKEN").ok();
            // Headed: the UI probes HALTERIO_IPC_PORT and connects to a running
            // daemon, or embeds the engine in-process (ARCHITECTURE §1).
            halterio_ui::run_app(halterio_ui::UiConfig {
                data_dir: paths::data_dir(),
                ipc_port: std::env::var("HALTERIO_IPC_PORT")
                    .ok()
                    .and_then(|p| p.parse().ok())
                    .unwrap_or(28654),
                edge_url: edge_url_from_env(),
                workos_client_id: workos_client_id_from_env(&edge_token),
                edge_token,
                org_id: std::env::var("HALTERIO_ORG_ID").ok(),
                default_harness: halterio_ui::HarnessId::ClaudeCode,
                initial_url: cli.open_url,
            });
            Ok(())
        }
    }
}

#[cfg(windows)]
fn attach_parent_console() {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE,
        STD_OUTPUT_HANDLE, SetStdHandle,
    };

    // The GUI subsystem prevents Explorer from creating a console at startup.
    // Reuse an existing parent's console for CLI output and cargo run, without
    // allocating one. Attach before Clap so help and argument errors work too.
    // Preserve redirected pipes/files: attaching may replace standard handles.
    unsafe {
        let saved = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
            .map(|id| (id, GetStdHandle(id)));
        if AttachConsole(ATTACH_PARENT_PROCESS) != 0 {
            for (id, handle) in saved {
                if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
                    SetStdHandle(id, handle);
                }
            }
        }
    }
}

/// `halterio sync`: dial the running engine's IPC and print per-room sync state.
/// The introspection surface every 2026-08 incident was missing — "is this
/// device's workspace room actually receiving?" as a one-liner.
/// `halterio quiesce`'s exit status when the engine is busy (EX_TEMPFAIL); the
/// edge's sleep workflow reads it (`QUIESCE_BUSY_EXIT`).
const QUIESCE_BUSY_EXIT: i32 = 75;

async fn quiesce_cli(ipc_port: u16, data_dir: &std::path::Path) -> anyhow::Result<()> {
    let client = halterio_rpc::connect_ipc(ipc_port, Some(data_dir))
        .await
        .map_err(|e| anyhow::anyhow!("no engine listening on 127.0.0.1:{ipc_port} ({e})"))?;
    let reply = client
        .call(halterio_rpc::methods::QUIESCE_FOR_SLEEP, serde_json::json!({}))
        .await
        .map_err(|e| anyhow::anyhow!("QuiesceForSleep failed: {e}"))?;
    if reply["quiesced"].as_bool() == Some(true) {
        println!("quiesced");
        return Ok(());
    }
    eprintln!(
        "busy: {}",
        reply["busy"].as_str().unwrap_or("the engine is busy")
    );
    std::process::exit(QUIESCE_BUSY_EXIT);
}

async fn idle_cli(ipc_port: u16, data_dir: &std::path::Path, json: bool) -> anyhow::Result<()> {
    let client = halterio_rpc::connect_ipc(ipc_port, Some(data_dir))
        .await
        .map_err(|e| anyhow::anyhow!("no engine listening on 127.0.0.1:{ipc_port} ({e})"))?;
    let reply = client
        .call(halterio_rpc::methods::IDLE_STATUS, serde_json::json!({}))
        .await
        .map_err(|e| anyhow::anyhow!("IdleStatus failed: {e}"))?;
    if json {
        println!("{reply}");
    } else if reply["busy"].as_bool() == Some(true) {
        println!("busy: {}", reply["why"].as_str().unwrap_or("working"));
    } else {
        let since = reply["idleSinceMs"].as_i64().unwrap_or(0);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64);
        println!("idle for {} s", (now - since).max(0) / 1000);
    }
    Ok(())
}

async fn vault_enroll_cli(ipc_port: u16, data_dir: &std::path::Path) -> anyhow::Result<()> {
    let var = |name: &str| {
        std::env::var(name)
            .ok()
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| anyhow::anyhow!("{name} is not set"))
    };
    let enroll = var(halterio_engine::computer_vault::ENROLL_ENV)?;
    let edge_url = var(halterio_engine::computer_vault::EDGE_ENV)?;
    let client = halterio_rpc::connect_ipc(ipc_port, Some(data_dir))
        .await
        .map_err(|e| anyhow::anyhow!("no engine listening on 127.0.0.1:{ipc_port} ({e})"))?;
    let reply = client
        .call(
            halterio_rpc::methods::CLOUD_VAULT_ENROLL,
            serde_json::json!({ "enroll": enroll, "edgeUrl": edge_url }),
        )
        .await
        .map_err(|e| anyhow::anyhow!("CloudVaultEnroll failed: {e}"))?;
    println!(
        "vault-enrolled {}",
        reply["deviceId"].as_str().unwrap_or_default()
    );
    Ok(())
}

async fn sync_cli(ipc_port: u16, data_dir: &std::path::Path) -> anyhow::Result<()> {
    let client = halterio_rpc::connect_ipc(ipc_port, Some(data_dir))
        .await
        .map_err(|e| {
            anyhow::anyhow!("no engine listening on 127.0.0.1:{ipc_port} ({e}) — is halterio running?")
        })?;
    let status = client
        .call(halterio_rpc::methods::SYNC_STATUS, serde_json::json!({}))
        .await
        .map_err(|e| anyhow::anyhow!("SyncStatus failed: {e}"))?;
    let now = status.get("nowMs").and_then(|v| v.as_i64()).unwrap_or(0);
    let age = |ms: i64| -> String {
        if ms <= 0 {
            return "never".into();
        }
        let s = (now - ms).max(0) / 1000;
        if s >= 3600 {
            format!("{}h{}m ago", s / 3600, (s % 3600) / 60)
        } else if s >= 60 {
            format!("{}m{}s ago", s / 60, s % 60)
        } else {
            format!("{s}s ago")
        }
    };
    let room_line = |room: Option<&serde_json::Value>| -> String {
        let Some(room) = room else {
            return "no room (dialing or edge-less)".into();
        };
        let get = |k: &str| room.get(k).and_then(|v| v.as_i64()).unwrap_or(0);
        // REJECTED is loud and only shown when nonzero: rejected writes with
        // a fresh-looking room is exactly the latched-session wedge
        // (2026-08-04) this readout previously masked.
        let rejected = get("rejected");
        format!(
            "{} pushed {} · acked {} · rejoins {} probes {} resyncs {} drops {}{}",
            if room.get("connected").and_then(|v| v.as_bool()) == Some(true) {
                "connected ·"
            } else {
                "DISCONNECTED ·"
            },
            age(get("lastPushedMs")),
            age(get("lastAckMs")),
            get("rejoins"),
            get("probes"),
            get("fullResyncs"),
            get("disconnects"),
            if rejected > 0 {
                format!(" REJECTED {rejected}")
            } else {
                String::new()
            },
        )
    };
    println!(
        "Device:    {}",
        status
            .get("deviceId")
            .and_then(|v| v.as_str())
            .unwrap_or("?")
    );
    println!(
        "Workspace: {}",
        room_line(status.get("workspace").filter(|v| !v.is_null()))
    );
    let chats = status
        .get("chats")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if chats.is_empty() {
        println!("Chats:     none open");
    }
    // Chat rooms speak chat2: cursor/head tell "am I caught up?", pending
    // tells "did my writes leave?", resets/rejected are the loud tells.
    let chat_line = |room: Option<&serde_json::Value>| -> String {
        let Some(room) = room else {
            return "no room (dialing or edge-less)".into();
        };
        let get = |k: &str| room.get(k).and_then(|v| v.as_u64()).unwrap_or(0);
        let resets = get("serverResets");
        let rejected = get("rejected");
        format!(
            "{} cursor {}/{} · pending {} · rows {} ({}KB) · rejoins {} drops {}{}{}",
            if room.get("connected").and_then(|v| v.as_bool()) == Some(true) {
                "connected ·"
            } else {
                "DISCONNECTED ·"
            },
            get("cursor"),
            get("headSeq"),
            get("pendingPushes"),
            get("rowCount"),
            get("rowBytes") / 1024,
            get("rejoins"),
            get("disconnects"),
            if resets > 0 {
                format!(" RESETS {resets}")
            } else {
                String::new()
            },
            if rejected > 0 {
                format!(" REJECTED {rejected}")
            } else {
                String::new()
            },
        )
    };
    for chat in &chats {
        println!(
            "Chat {}: {}",
            chat.get("chatId")
                .and_then(|v| v.as_str())
                .map(|s| &s[..s.len().min(8)])
                .unwrap_or("?"),
            chat_line(chat.get("room").filter(|v| !v.is_null()))
        );
    }
    Ok(())
}

#[cfg(test)]
mod cli_tests {
    use super::*;

    /// The URL handlers run `halterio -- <url>` (dist/windows/halterio.iss,
    /// halterio.desktop): after `--` the argument is the URL, never a
    /// subcommand or a flag, and plain `halterio <url>` keeps working.
    #[test]
    fn a_url_after_double_dash_is_only_ever_the_url() {
        let cli = Cli::try_parse_from(["halterio", "--", "halterio://open/chat/x"]).unwrap();
        assert!(cli.command.is_none());
        assert_eq!(cli.open_url.as_deref(), Some("halterio://open/chat/x"));

        let cli = Cli::try_parse_from(["halterio", "--", "headless"]).unwrap();
        assert!(cli.command.is_none(), "a subcommand name after -- is a URL");
        assert_eq!(cli.open_url.as_deref(), Some("headless"));

        let cli = Cli::try_parse_from(["halterio", "--", "--wait-for-exit=1"]).unwrap();
        assert_eq!(cli.open_url.as_deref(), Some("--wait-for-exit=1"));

        let cli = Cli::try_parse_from(["halterio", "halterio://open/chat/x"]).unwrap();
        assert_eq!(cli.open_url.as_deref(), Some("halterio://open/chat/x"));
    }

    /// The edge runs exactly this (docs/design/halterio-bot.md §11.3).
    #[test]
    fn bot_deliver_takes_a_task_file() {
        let cli = Cli::try_parse_from(["halterio", "bot", "deliver", "--task-file", "/tmp/t.json"])
            .unwrap();
        let Some(Command::Bot {
            command: bot_cli::BotCommand::Deliver { task_file },
        }) = cli.command
        else {
            panic!("not bot deliver");
        };
        assert_eq!(task_file, std::path::PathBuf::from("/tmp/t.json"));
        assert!(Cli::try_parse_from(["halterio", "bot", "deliver"]).is_err());
    }
}
