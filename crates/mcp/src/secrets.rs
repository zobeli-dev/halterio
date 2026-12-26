//! `request_secret` (docs/design/secret-requests.md): ask the person for a
//! token, password, PIN or pairing code through a masked card in Halterio,
//! without the value entering the conversation. Offered only to an agent
//! Halterio launched in a chat; the engine hosting it keeps the value.

use anyhow::Context;
use halterio_rpc::methods;
use serde_json::{Value, json};

use crate::halterio::Halterio;
use crate::tools::ToolDef;

pub(crate) const REQUEST_SECRET: &str = "request_secret";

const DESCRIPTION: &str = "\
Ask the user for one secret only they can give (an API token, password, PIN or pairing code) \
through a masked card in Halterio, instead of asking in chat. One value per card. The call waits \
for the user. You never see the value:\n\
- `delivery: \"secretRef\"` (default) returns a one-use `secretRef` for a Halterio tool that takes \
one, such as an automation tool's `env` in create_automation or update_automation. It works only \
from this chat and expires after 24 hours.\n\
- `delivery: \"file\"` returns the path of an owner-only file holding the value, for your own \
commands: read it inside the command, e.g. `gh auth login --with-token < \"<file>\"` or `curl -H \
\"Authorization: Bearer $(cat '<file>')\"`. Never print, echo, log or copy it, and never put it in \
a file you commit. It is deleted after 24 hours.\n\
On `declined`, don't ask again in chat or any other way: say what is blocked and continue \
without it.";

pub(crate) fn catalog() -> Vec<ToolDef> {
    vec![ToolDef {
        name: REQUEST_SECRET,
        description: DESCRIPTION,
        input_schema: json!({
            "type": "object",
            "properties": {
                "label": {
                    "type": "string",
                    "description": "The card's title, such as 'GitHub token'."
                },
                "reason": {
                    "type": "string",
                    "description": "What it is for and where the user gets it."
                },
                "placeholder": {
                    "type": "string",
                    "description": "Hint shown in the empty field, such as 'ghp_…'."
                },
                "delivery": {
                    "type": "string",
                    "enum": ["secretRef", "file"],
                    "description": "secretRef (default) for a Halterio tool; file for your own commands."
                },
                "timeoutMs": {
                    "type": "integer",
                    "minimum": 1000,
                    "maximum": 3_600_000,
                    "description": "How long to wait for the user. Default 10 minutes."
                }
            },
            "required": ["label", "reason"]
        }),
    }]
}

pub(crate) fn handles(name: &str) -> bool {
    name == REQUEST_SECRET
}

pub(crate) async fn call(halterio: &Halterio, args: Value) -> anyhow::Result<Value> {
    let chat_id = halterio
        .origin()
        .chat_id
        .clone()
        .context("request_secret works only for an agent Halterio launched in a chat")?;
    let text = |key: &str| {
        args.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let label = text("label").context("label is required")?;
    let reason = text("reason").context("reason is required")?;
    let delivery = match text("delivery").as_deref() {
        None | Some("secretRef") => "secretRef",
        Some("file") => "file",
        Some(other) => anyhow::bail!("delivery must be secretRef or file, not {other}"),
    };
    halterio
        .call(
            methods::REQUEST_SECRET,
            json!({
                "chatId": chat_id,
                "label": label,
                "reason": reason,
                "placeholder": text("placeholder"),
                "delivery": delivery,
                "timeoutMs": args.get("timeoutMs").and_then(Value::as_u64),
            }),
        )
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tool_never_takes_a_value() {
        let def = &catalog()[0];
        let properties = def.input_schema["properties"].as_object().unwrap();
        assert!(!properties.contains_key("value"));
        assert!(!properties.contains_key("secret"));
        assert_eq!(def.input_schema["required"], json!(["label", "reason"]));
    }
}
