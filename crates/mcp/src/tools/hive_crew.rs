//! A bug takes a session that already exists into its crew, or lets one go
//! (docs/design/hive.md §7, H4). Offered only to a bug's agent, like
//! `hive_file`. The engine decides (`Mutate adoptIntoCrew | releaseFromCrew`,
//! `halterio_doc::RegistryDoc::adopt_into_crew`) and its refusal is a
//! sentence the agent can pass on to the person as it is.

use futures::future::BoxFuture;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{ToolDef, Tools};

pub(super) const TAKE_TOOL: &str = "take_into_crew";
pub(super) const RELEASE_TOOL: &str = "release_from_crew";

const TAKE_DESCRIPTION: &str = "Take a session that already exists into your crew, when the person asks you to (\"take the login fix into your crew\"). It must be a top-level session in one of your projects: not a bug, not another chat's side chat, not in another crew. It keeps its history; from its next turn it reports to you like a crew session you started, and your messages to it carry your crew rules. A turn it is running now stays the person's. Then send it its task with `send_message`, or leave it be if the person only wanted it in the crew. On a refusal, tell the person the reason as it is.";

const RELEASE_DESCRIPTION: &str = "Release a session from your crew, when the person asks you to (\"release the login fix\"): it goes back to the person's Sessions list with its history and pull requests, and stops reporting to you. Note it in your notes. Only your own crew.";

fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "chat": { "type": "string", "description": "The session: its id, a unique id prefix, or its exact title (`list_chats` has them)." }
        },
        "required": ["chat"]
    })
}

pub(super) fn defs() -> [ToolDef; 2] {
    [
        ToolDef {
            name: TAKE_TOOL,
            description: TAKE_DESCRIPTION,
            input_schema: schema(),
        },
        ToolDef {
            name: RELEASE_TOOL,
            description: RELEASE_DESCRIPTION,
            input_schema: schema(),
        },
    ]
}

pub(super) fn handles(name: &str) -> bool {
    name == TAKE_TOOL || name == RELEASE_TOOL
}

#[derive(Deserialize)]
pub(super) struct CrewArgs {
    chat: String,
}

impl Tools {
    /// [`TAKE_TOOL`] or [`RELEASE_TOOL`], arguments and all. Boxed in a plain
    /// function so `Tools::call`'s frame holds one pointer, not this future
    /// (its tests run close to their stack).
    pub(super) fn crew_tool<'a>(
        &'a self,
        name: &'a str,
        args: Value,
    ) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            let args: CrewArgs = super::parse(args)?;
            self.crew_tool_inner(name, args)
                .await
                .map_err(|e| format!("{e:#}"))
        })
    }

    async fn crew_tool_inner(&self, name: &str, args: CrewArgs) -> anyhow::Result<Value> {
        let lead = self
            .halterio
            .origin()
            .chat_id
            .clone()
            .ok_or_else(|| anyhow::anyhow!("only a bug's own session can change its crew"))?;
        let chat = self.halterio.resolve_chat(&args.chat).await?;
        let take = name == TAKE_TOOL;
        let op = if take {
            json!({ "op": "adoptIntoCrew", "chatId": chat.id, "bugChatId": lead })
        } else {
            json!({ "op": "releaseFromCrew", "chatId": chat.id, "bugChatId": lead })
        };
        self.halterio.mutate(op).await.map_err(|error| {
            // The engine's refusal is the message; the method name is noise.
            let text = format!("{error:#}");
            let prefix = format!("{}: ", halterio_rpc::methods::MUTATE);
            anyhow::anyhow!("{}", text.strip_prefix(&prefix).unwrap_or(&text))
        })?;
        Ok(if take {
            json!({
                "chatId": chat.id,
                "title": chat.title,
                "inCrew": true,
                "note": "It is in your crew. From its next turn it reports to you, and your messages to it carry your crew rules. Halterio lists it under Crew now in your guide, so don't add it to your notes.",
            })
        } else {
            json!({
                "chatId": chat.id,
                "title": chat.title,
                "inCrew": false,
                "note": "It is the person's own session again, with its history and pull requests, and no longer reports to you.",
            })
        })
    }
}
