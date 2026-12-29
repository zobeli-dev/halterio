//! A bug's tools for what it tries to move (H20, docs/design/hive.md §10)
//! and for asking another bug (H22, §5). Offered only to a bug's agent, like
//! `hive_file`.
//!
//! `propose_outcome` and `suggest_goal` only propose: the person approves
//! the command and sets the goal, and the engine refuses an agent both
//! (`rpc/agent_gate.rs`). How the outcome stands is in the bug's guide
//! (`LEAD.md`), so there is no tool to read it: every tool's description is
//! paid for in every session, the guide only when it is read.

use halterio_proto::hive::{OutcomeAction, OutcomeProposal};
use halterio_rpc::methods;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::tools::ToolDef;

const PROPOSE: &str = "propose_outcome";
const SUGGEST: &str = "suggest_goal";
const ASK: &str = "ask_bug";

const PROPOSE_DESCRIPTION: &str = "Propose one number to the person that shows whether your work helps, and the command that measures it. Halterio runs the command itself, in your project, once the person approves it; its last line must be the number. Your guide’s Outcome section says how it stands.";
const SUGGEST_DESCRIPTION: &str = "Once your outcome has been measured: suggest where it should get to and how many turns a week that is worth. The person sets the goal.";
const ASK_DESCRIPTION: &str = "Ask another bug in the Hive something it knows (your guide lists them). It gets a turn of its own, and its final reply comes back to you as a new message: end your turn, don’t wait for it.";

pub(in crate::tools) fn defs() -> [ToolDef; 3] {
    [
        ToolDef {
            name: PROPOSE,
            description: PROPOSE_DESCRIPTION,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "title": { "type": "string", "maxLength": halterio_proto::hive::OUTCOME_TITLE_CHARS, "description": "What is measured: “Flaky failures a week”." },
                    "unit": { "type": "string", "maxLength": halterio_proto::hive::OUTCOME_UNIT_CHARS, "description": "After the number: %, ms." },
                    "better": { "type": "string", "enum": ["lower", "higher"] },
                    "command": { "type": "string", "description": "Reads and prints, changes nothing." },
                    "every": { "type": "string", "enum": ["hour", "day", "week"], "default": "day" },
                    "timeoutSecs": { "type": "integer", "minimum": 1, "maximum": halterio_proto::hive::MAX_MEASURE_SECS },
                    "why": { "type": "string", "maxLength": halterio_proto::hive::OUTCOME_WHY_CHARS, "description": "How it is measured, in plain words." },
                    "target": { "type": "number" },
                    "weeklyTurns": { "type": "integer", "minimum": 1 }
                },
                "required": ["title", "better", "command"]
            }),
        },
        ToolDef {
            name: SUGGEST,
            description: SUGGEST_DESCRIPTION,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "target": { "type": "number" },
                    "weeklyTurns": { "type": "integer", "minimum": 1 }
                },
                "required": ["target"]
            }),
        },
        ToolDef {
            name: ASK,
            description: ASK_DESCRIPTION,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "bug": { "type": "string", "description": "Its name, or its session id." },
                    "message": { "type": "string", "maxLength": halterio_proto::hive::ASK_CHARS }
                },
                "required": ["bug", "message"]
            }),
        },
    ]
}

pub(in crate::tools) fn handles(name: &str) -> bool {
    matches!(name, PROPOSE | SUGGEST | ASK)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SuggestArgs {
    target: f64,
    #[serde(default)]
    weekly_turns: Option<u32>,
}

#[derive(Deserialize)]
struct AskArgs {
    bug: String,
    message: String,
}

pub(in crate::tools) async fn call(
    halterio: &crate::Halterio,
    name: &str,
    args: Value,
) -> Result<Value, String> {
    let chat_id = halterio
        .origin()
        .chat_id
        .clone()
        .ok_or("Only a bug in the Hive can do that.")?;
    // The engine holds the call to this session's own bug, whatever it says.
    let call = async |method: &'static str, mut params: Value| {
        params["chatId"] = chat_id.clone().into();
        params["agentOrigin"] = halterio.agent_origin();
        halterio.call(method, params).await.map_err(|error| {
            // The engine's refusal is the message; the method name is noise.
            let text = format!("{error:#}");
            text.strip_prefix(&format!("{method}: "))
                .unwrap_or(&text)
                .to_owned()
        })
    };
    if name == ASK {
        let args: AskArgs = crate::tools::parse(args)?;
        let asked = call(
            methods::ASK_HIVE_BUG,
            json!({ "bug": args.bug, "message": args.message }),
        )
        .await?;
        return Ok(json!({
            "asked": asked["bug"],
            "chatId": asked["chatId"],
            "note": "Its answer starts your next turn. End this one.",
        }));
    }
    let (action, note) = if name == PROPOSE {
        let proposal: OutcomeProposal = crate::tools::parse(args)?;
        // Checked here as the engine checks it, without the round trip.
        let proposal = proposal.validate()?;
        (
            OutcomeAction::Propose { proposal },
            "Halterio asks the person for it under Needs you, so don’t add a line about it to your digest. Nothing runs until they approve the command.",
        )
    } else {
        let args: SuggestArgs = crate::tools::parse(args)?;
        (
            OutcomeAction::SuggestGoal {
                target: args.target,
                weekly_turns: args.weekly_turns,
            },
            "Halterio asks the person for it under Needs you, so don’t add a line about it to your digest. They set the goal.",
        )
    };
    let action = serde_json::to_value(action).map_err(|error| error.to_string())?;
    call(methods::HIVE_OUTCOME, json!({ "action": action })).await?;
    Ok(json!({ "proposed": true, "note": note }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Three tools in every bug's session: together no longer than one
    /// ordinary description.
    #[test]
    fn the_descriptions_stay_short() {
        let all: usize = defs().iter().map(|tool| tool.description.chars().count()).sum();
        assert!(all <= 750, "{all}");
        for tool in defs() {
            assert!(handles(tool.name));
        }
    }

    #[test]
    fn a_proposal_s_arguments_are_the_engine_s() {
        let def = &defs()[0];
        let proposal: OutcomeProposal = serde_json::from_value(json!({
            "title": "Slow pages", "unit": "ms", "better": "lower", "command": "echo 8",
            "every": "week", "timeoutSecs": 30, "why": "The slowest page", "target": 5,
            "weeklyTurns": 20,
        }))
        .unwrap();
        let sent = serde_json::to_value(proposal.validate().unwrap()).unwrap();
        for name in def.input_schema["properties"].as_object().unwrap().keys() {
            assert!(!sent[name].is_null(), "{name}");
        }
    }
}
