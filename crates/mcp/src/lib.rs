//! halterio-mcp — a Model Context Protocol server over the running engine.
//!
//! `halterio mcp` speaks MCP (JSON-RPC 2.0, newline-delimited) on stdin/stdout
//! and proxies every tool into the engine's localhost IPC — the same
//! `halterio_rpc` WebSocket the headed app and `halterio sync` dial. Nothing here
//! talks to the edge or touches the filesystem: the engine stays the single
//! authority for chats, devices, projects, and the command plane.
//!
//! The server is hand-rolled rather than an SDK: the MCP surface a stdio
//! tool server needs is five methods (`initialize`, `ping`, `tools/list`,
//! `tools/call`, and the `initialized` notification), and the repo already
//! owns JSON-RPC framing for the Codex and ACP drivers. Zero new crates.
//!
//! When the engine launches a harness it can inject this server into the
//! agent's MCP config with `HALTERIO_CHAT_ID` / `HALTERIO_DEVICE_ID` in the
//! environment. Every send from such an agent is then attributed to its
//! originating chat, and a chat can never message itself.

mod automations;
// Halterio: Cloud sandboxes (docs/design/cloud-sandboxes.md).
mod cloud_sandbox;
mod computer;
mod computer_apps;
mod computer_desktop;
// Halterio: customizations an agent writes (docs/customizations.md).
mod customizations;
mod design;
// Halterio: a session's persistent goal (IM3).
mod goals;
mod html;
// Halterio: dialogs an agent makes to ask the person (`ask_with_dialog`).
mod dialogs;
// Halterio: images an agent shows in its chat (`show_image`).
mod images;
mod jsonrpc;
mod mesh;
mod proxy;
mod pull_requests;
// Review F2-2: a held run reads and reviews its own pull request.
mod run_pull_requests;
mod secrets;
mod terminal_programs;
mod waiting;
mod simulators;
mod tools;
mod transcript;
mod halterio;

pub use jsonrpc::serve_stdio;
pub use tools::{ToolDef, Tools};
pub use transcript::{RenderOptions, RenderedMessage, render_entries};
pub use halterio::{Origin, Halterio};

/// How `halterio mcp` finds the engine and who it speaks for.
#[derive(Debug, Clone)]
pub struct McpConfig {
    /// Loopback IPC port of the engine to proxy (`HALTERIO_IPC_PORT`, default 28654).
    pub ipc_port: u16,
    /// The engine's data dir, whose `ipc-token` authenticates the IPC dial
    /// (`HALTERIO_DATA_DIR`; the `halterio` binary fills in its default). The token
    /// itself is resolved at every dial — `HALTERIO_IPC_TOKEN`, then the
    /// `HALTERIO_IPC_TOKEN_FILE` the engine injects, then `{data_dir}/ipc-token`
    /// — so a long-lived server follows the engine across restarts.
    pub data_dir: Option<std::path::PathBuf>,
    /// The chat whose agent spawned this server, when injected by the engine.
    pub origin: Origin,
}

impl McpConfig {
    /// Resolve from the process environment: `HALTERIO_IPC_PORT` /
    /// `HALTERIO_DATA_DIR` for the engine, `HALTERIO_CHAT_ID` / `HALTERIO_DEVICE_ID`
    /// for the originating chat.
    pub fn from_env() -> Self {
        let ipc_port = std::env::var("HALTERIO_IPC_PORT")
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or(28654);
        Self {
            ipc_port,
            data_dir: std::env::var_os("HALTERIO_DATA_DIR")
                .filter(|dir| !dir.is_empty())
                .map(std::path::PathBuf::from),
            origin: Origin::from_env(),
        }
    }
}

/// Run the MCP server on this process's stdin/stdout until stdin closes.
pub async fn run(config: McpConfig) -> anyhow::Result<()> {
    let halterio = std::sync::Arc::new(Halterio::new(
        config.ipc_port,
        config.data_dir,
        config.origin,
    ));
    // A session also gets the computer's connectors (IM9), and an
    // automation run the MCP servers its automation lists.
    let tools = Tools::new(halterio).with_session_tools();
    serve_stdio(std::sync::Arc::new(tools)).await
}
