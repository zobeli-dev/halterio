//! `goal_update` (IM3, docs/design/goals.md): the agent says its session's
//! goal is met, or that it can't go on without the person. Offered to an
//! agent Halterio launched in a top-level chat; side chats can't have goals.
//!
//! The server's instructions don't mention it: they are already past Claude
//! Code's 4,096-character cut. Each goal turn's message asks for it by name.

use anyhow::Context;
use halterio_proto::goals::{GoalAction, GoalReport};
use halterio_rpc::methods;
use serde_json::{Value, json};

use crate::halterio::Halterio;
use crate::tools::ToolDef;

pub(crate) const GOAL_UPDATE: &str = "goal_update";

const DESCRIPTION: &str = "\
Report on this session's Halterio goal, when a \"[Halterio goal …]\" message gave you one. \
`achieved`: the goal is met; Halterio stops starting new turns. `blocked`: you can't go on \
without the user; the goal pauses until they resume it. `summary` is one line the user reads: \
what you did, or what you need. Don't call it for a step that is merely done: carry on, and the \
next turn starts on its own.";

pub(crate) fn catalog() -> Vec<ToolDef> {
    vec![ToolDef {
        name: GOAL_UPDATE,
        description: DESCRIPTION,
        input_schema: json!({
            "type": "object",
            "properties": {
                "status": {
                    "type": "string",
                    "enum": ["achieved", "blocked"],
                    "description": "achieved when the goal is met; blocked when you need the user."
                },
                "summary": {
                    "type": "string",
                    "description": "One line: what you did, or what you need from the user."
                }
            },
            "required": ["status", "summary"],
        }),
    }]
}

pub(crate) fn handles(name: &str) -> bool {
    name == GOAL_UPDATE
}

pub(crate) async fn call(halterio: &Halterio, args: Value) -> anyhow::Result<Value> {
    let chat_id = halterio
        .origin()
        .chat_id
        .clone()
        .context("this tool works only for an agent Halterio launched in a chat")?;
    let status = match args.get("status").and_then(Value::as_str) {
        Some("achieved") => GoalReport::Achieved,
        Some("blocked") => GoalReport::Blocked,
        _ => anyhow::bail!("status must be \"achieved\" or \"blocked\""),
    };
    let summary = args
        .get("summary")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let action = GoalAction::Report { status, summary };
    let reply = halterio
        .call(
            methods::GOAL,
            json!({ "chatId": chat_id, "action": action }),
        )
        .await?;
    let goal = reply.get("goal").cloned().unwrap_or(Value::Null);
    Ok(json!({
        "recorded": true,
        "status": goal.get("status").cloned().unwrap_or(Value::Null),
        "next": match status {
            GoalReport::Achieved => "The goal is done: no further turns will start. Finish your reply.",
            GoalReport::Blocked => "The goal is paused until the user resumes it. Say what you need in your reply.",
        },
    }))
}
