//! What an agent's token reaches (security audit 2026-12-05, AG-3 / LO-3).
//!
//! The engine hands the `halterio mcp` servers it injects into agents' runs
//! the agent-scoped bearer (`ipc-token-agent`, [`crate::ipc_auth`]), and a
//! connection that presents it is served as [`Caller::Agent`]. That caller
//! is held to [`allowed`]: the methods `halterio mcp` itself calls, and for
//! the broad ones (`Mutate`, `Goal`, `ParentWake`) only the verbs its tools
//! send. Everything else, in particular the person's own approvals and
//! switches (saving, approving or deleting automations, answering secret
//! requests, the notify hook, pairing and remote access, Mesh, Computer Use
//! and keep-awake settings, the account lock, updates), is refused before
//! any handler runs, whatever an agent that read the token file sends.
//!
//! A tool that needs a new method adds it here, with a test in
//! `crates/mcp` calling it.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;

use crate::methods;
use crate::{RpcError, RpcReply, RpcService};

/// Shown when an agent's call is refused.
pub const REFUSAL: &str =
    "Only the person can do that in Halterio; an agent’s Halterio tools can’t";

/// The `Mutate` ops the Halterio MCP server's tools send.
const MUTATE_OPS: &[&str] = &[
    "createChat",
    "renameChat",
    "setChatArchived",
    "linkChatPullRequest",
    "unlinkChatPullRequest",
    "adoptIntoCrew",
    "releaseFromCrew",
    "setHiveNeeds",
    "setHivePurpose",
];

/// The methods an agent's token may call at all.
fn method_allowed(method: &str) -> bool {
    matches!(
        method,
        // Reads.
        methods::ENGINE_INFO
            | methods::LOCAL_DEVICE
            | methods::WATCH_DEVICES
            | methods::WATCH_SPACES
            | methods::WATCH_CHATS
            | methods::WATCH_SESSIONS
            | methods::WATCH_SIDEBAR_PREFERENCES
            | methods::WATCH_DOC_MESSAGES
            | methods::LIST_HARNESSES
            | methods::LIST_MODELS
            | methods::LIST_AGENT_ACCOUNTS
            | methods::GET_MESH_SETTINGS
            | methods::GET_ORCHESTRATION_SETTINGS
            | methods::GET_CHAT_CHECKOUT
            | methods::GET_COMMAND_STATUS
            | methods::GET_SESSION_CONNECTORS
            | methods::GET_AUTOMATION_RUN_TOOLS
            | methods::RESOLVE_CLOUD_COMPUTER
            // The run's own pull request: the engine picks which (F2-2).
            | methods::PULL_REQUEST_TOOL
            // Chats: create, message, answer, stop, report.
            | methods::MUTATE
            | methods::QUEUE_COMMAND
            | methods::QUEUE_MESSAGE
            | methods::PARENT_WAKE
            | methods::REPORT_SIDE_CHAT_RESULT
            | methods::REMOVE_CHAT_WORKTREE
            | methods::SET_CHAT_WAITING
            | methods::START_WATCHER
            | methods::GOAL
            | methods::REQUEST_SECRET
            // Ask the person, or stop asking; never answer.
            | methods::OPEN_DIALOG
            | methods::CLOSE_DIALOG
            | methods::PROPOSE_HIVE_BUG
            | methods::HIVE_OUTCOME
            | methods::ASK_HIVE_BUG
            // Automations: read, propose (the person approves), run, the
            // run's own memory, result and next time.
            | methods::LIST_AUTOMATIONS
            | methods::LIST_AUTOMATION_RUNS
            | methods::GET_AUTOMATION_MEMORY
            | methods::SET_AUTOMATION_MEMORY
            | methods::RUN_AUTOMATION
            | methods::PROPOSE_AUTOMATION_CHANGE
            | methods::REPORT_AUTOMATION_RESULT
            | methods::RESCHEDULE_AUTOMATION
            // Showing things in the session.
            | methods::PUBLISH_VISUAL
            | methods::PUBLISH_IMAGE
            | methods::PUBLISH_HTML
            | methods::PREVIEW_HTML
            | methods::DESIGN_OPEN
            | methods::DESIGN_SCREENSHOT
            | methods::DESIGN_CONSOLE
            | methods::DESIGN_SELECTION
            // Customizations: write one, see how it runs. Its service is
            // the window's to call, never an agent's (LO-5).
            | methods::LIST_CUSTOMIZATIONS
            | methods::NEW_CUSTOMIZATION
            | methods::CUSTOMIZATION_STATUS
            // Simulators.
            | methods::REFRESH_SIMULATORS
            | methods::OPEN_SIMULATOR
            | methods::SHUTDOWN_SIMULATOR
            | methods::SIMULATOR_SCREENSHOT
            // Computer Use: the engine holds these to the person's switch.
            | methods::COMPUTER_USE_SCREENSHOT
            | methods::COMPUTER_USE_ACTION
            | methods::COMPUTER_USE_APPS
            | methods::COMPUTER_USE_APP_STATE
            | methods::COMPUTER_USE_APP_ACTION
            | methods::COMPUTER_USE_DESKTOP
            // Cloud sandboxes: the `sandbox_*` tools. The engine pins the
            // chat to the caller's own session and holds a Read only one's
            // changes on the sandbox (`cloud_sandbox::dispatch`). Held
            // changes (`CloudSandboxPatch`), the switches and the account's
            // list stay the person's.
            | methods::CLOUD_SANDBOX_TOOLS
            | methods::CLOUD_SANDBOX_RUN
            | methods::CLOUD_SANDBOX_RUNS
            | methods::CLOUD_SANDBOX_OUTPUT
            | methods::CLOUD_SANDBOX_STOP_RUN
            | methods::CLOUD_SANDBOX_EXPOSE
            | methods::CLOUD_SANDBOX_RELEASE
            // Programs (DAN-113): the `terminal_*` tools. The engine pins
            // them to the caller's own session (`rpc/chat_programs.rs`).
            | methods::CHAT_PROGRAM_TOOLS
            | methods::RUN_CHAT_PROGRAM
            | methods::WATCH_CHAT_PROGRAMS
            | methods::READ_CHAT_PROGRAM_OUTPUT
            | methods::STOP_CHAT_PROGRAM
    )
}

/// May an agent's token call `method` with `params`?
pub fn allowed(method: &str, params: &Value) -> bool {
    if !method_allowed(method) {
        return false;
    }
    let text = |pointer: &str| params.pointer(pointer).and_then(Value::as_str);
    match method {
        methods::MUTATE => text("/op").is_some_and(|op| MUTATE_OPS.contains(&op)),
        // An agent reports on its goal; the person sets, pauses and clears it.
        methods::GOAL => text("/action/kind") == Some("report"),
        // A bug proposes what to measure and where it could get to (H20).
        // Approving the command, the goal and more turns are the person's.
        methods::HIVE_OUTCOME => matches!(
            text("/action/kind"),
            Some("get" | "propose" | "suggestGoal")
        ),
        _ => true,
    }
}

/// `service` as an agent's token reaches it: [`allowed`] calls only.
pub fn scoped(service: Arc<dyn RpcService>) -> Arc<dyn RpcService> {
    Arc::new(AgentScoped(service))
}

struct AgentScoped(Arc<dyn RpcService>);

#[async_trait]
impl RpcService for AgentScoped {
    async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
        if !allowed(method, &params) {
            tracing::warn!(method, "rpc: refused an agent-token call outside its scope");
            return Err(RpcError::Failed(REFUSAL.into()));
        }
        self.0.handle(method, params).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_persons_approvals_and_switches_are_refused() {
        for method in [
            methods::SAVE_AUTOMATION,
            methods::APPROVE_HIVE_OUTCOME,
            methods::RESOLVE_DIALOG,
            methods::RESOLVE_AUTOMATION_CHANGE,
            methods::DELETE_AUTOMATION,
            methods::SET_AUTOMATION_ENABLED,
            methods::ANSWER_SECRET_REQUEST,
            methods::SET_NOTIFY_HOOK,
            methods::DECIDE_CUSTOMIZATION,
            methods::APPLY_UPDATE,
            methods::SET_REMOTE_ACCESS,
            methods::APPROVE_PAIRING,
            methods::SET_COMPUTER_USE_ENABLED,
            methods::SET_KEEP_AWAKE,
            methods::CALL_CUSTOMIZATION_SERVICE,
            methods::CHANGE_ACCOUNT_LOCK,
        ] {
            assert!(!allowed(method, &json!({})), "{method}");
        }
        // The account lock's local steps (#443) are the person's alone
        // (review F3-14).
        for action in ["resetHere", "confirmLock", "approve", "disable", "enable"] {
            assert!(
                !allowed(methods::CHANGE_ACCOUNT_LOCK, &json!({ "action": action })),
                "{action}"
            );
        }
    }

    #[test]
    fn the_runs_pull_request_tools_are_reachable() {
        assert!(allowed(methods::PULL_REQUEST_TOOL, &json!({ "action": "review" })));
        // The person's own pull request writes stay the person's.
        assert!(!allowed(methods::POST_CHANGE_REQUEST_COMMENT, &json!({})));
        assert!(!allowed(methods::MERGE_CHANGE_REQUEST, &json!({})));
    }

    #[test]
    fn the_terminal_tools_are_reachable() {
        // What `crates/mcp/src/terminal_programs.rs` calls.
        for method in [
            methods::CHAT_PROGRAM_TOOLS,
            methods::RUN_CHAT_PROGRAM,
            methods::WATCH_CHAT_PROGRAMS,
            methods::READ_CHAT_PROGRAM_OUTPUT,
            methods::STOP_CHAT_PROGRAM,
        ] {
            assert!(allowed(method, &json!({ "chatId": "c1" })), "{method}");
        }
        // The tab's own controls stay the person's.
        for method in [methods::OPEN_TERMINAL, methods::WRITE_TERMINAL, methods::CLOSE_TERMINAL] {
            assert!(!allowed(method, &json!({})), "{method}");
        }
    }

    #[test]
    fn the_sandbox_tools_are_reachable_and_the_persons_sandbox_calls_are_not() {
        // What `crates/mcp/src/cloud_sandbox.rs` calls (its listing test and
        // `crates/engine/tests/cloud_sandbox_agent.rs` drive them).
        for method in [
            methods::CLOUD_SANDBOX_TOOLS,
            methods::CLOUD_SANDBOX_RUN,
            methods::CLOUD_SANDBOX_RUNS,
            methods::CLOUD_SANDBOX_OUTPUT,
            methods::CLOUD_SANDBOX_STOP_RUN,
            methods::CLOUD_SANDBOX_EXPOSE,
            methods::CLOUD_SANDBOX_RELEASE,
        ] {
            assert!(allowed(method, &json!({ "chatId": "c1" })), "{method}");
        }
        for method in [
            methods::CLOUD_SANDBOX_PATCH,
            methods::SET_CLOUD_SANDBOX_SETTINGS,
            methods::CLOUD_SANDBOXES,
            methods::CLOUD_SANDBOX_START,
            methods::CLOUD_SANDBOX_STOP,
            methods::CLOUD_SANDBOX_DELETE,
            methods::CLOUD_SANDBOX_SCREEN,
            methods::CLOUD_SANDBOX_ENGINE_EXEC,
            // The account they run in, and who pays, is the person's.
            methods::CLOUD_PROVIDERS,
            methods::CLOUD_PROVIDER_CONNECT_START,
            methods::CLOUD_PROVIDER_CONNECT_POLL,
            methods::CLOUD_PROVIDER_PUT_KEY,
            methods::CLOUD_PROVIDER_DEFAULT,
            methods::CLOUD_PROVIDER_DISCONNECT,
            methods::SET_CLOUD_USE,
        ] {
            assert!(!allowed(method, &json!({ "chatId": "c1" })), "{method}");
        }
    }

    /// Continuing a session copies the person's whole conversation to
    /// another computer (DAN-130): theirs to decide, at every step of it.
    #[test]
    fn no_agent_continues_a_session_on_another_computer() {
        for method in [
            methods::CONTINUE_CHAT,
            methods::PREPARE_CHAT_CONTINUATION,
            methods::PREPARE_CONTINUATION_TARGET,
            methods::START_CHAT_CONTINUATION,
        ] {
            assert!(!allowed(method, &json!({ "chatId": "c1" })), "{method}");
        }
    }

    #[test]
    fn mutate_and_goal_take_only_the_tools_verbs() {
        assert!(allowed(methods::MUTATE, &json!({ "op": "createChat" })));
        assert!(allowed(methods::MUTATE, &json!({ "op": "setHiveNeeds" })));
        for op in [
            "setMesh",
            "deleteChat",
            "removeDevice",
            "setChatHost",
            "renameDevice",
            "setChatContinuedTo",
        ] {
            assert!(!allowed(methods::MUTATE, &json!({ "op": op })), "{op}");
        }
        assert!(!allowed(methods::MUTATE, &json!({})));
        assert!(allowed(methods::GOAL, &json!({ "action": { "kind": "report" } })));
        assert!(!allowed(methods::GOAL, &json!({ "action": { "kind": "set", "text": "x" } })));
        for kind in ["get", "propose", "suggestGoal"] {
            assert!(allowed(methods::HIVE_OUTCOME, &json!({ "action": { "kind": kind } })), "{kind}");
        }
        for kind in ["setGoal", "addTurns", "measureNow", "end"] {
            assert!(!allowed(methods::HIVE_OUTCOME, &json!({ "action": { "kind": kind } })), "{kind}");
        }
        assert!(!allowed(methods::HIVE_OUTCOME, &json!({})));
        for op in ["snoozeHiveNeed", "saveHiveTemplate", "removeHiveTemplate", "setHiveBug"] {
            assert!(!allowed(methods::MUTATE, &json!({ "op": op })), "{op}");
        }
    }

    #[tokio::test]
    async fn a_scoped_service_refuses_before_the_handler_runs() {
        struct Echo;
        #[async_trait]
        impl RpcService for Echo {
            async fn handle(&self, method: &str, _: Value) -> Result<RpcReply, RpcError> {
                Ok(RpcReply::Value(json!(method)))
            }
        }
        let service = scoped(Arc::new(Echo));
        let refused = service
            .handle(methods::SAVE_AUTOMATION, json!({ "confirmFullAccess": true }))
            .await;
        assert!(matches!(refused, Err(RpcError::Failed(why)) if why == REFUSAL));
        assert!(service.handle(methods::LIST_AUTOMATIONS, json!({})).await.is_ok());
    }
}
