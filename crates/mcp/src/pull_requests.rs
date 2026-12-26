//! Pull requests on the calling session (docs/design/inbox.md): a `gh pr
//! create` links itself, so these cover the rest, like a pull request the agent
//! took over or pushed to. Offered only to an agent Halterio launched in a chat.

use anyhow::Context;
use halterio_proto::SidebarPreferencesState;
use halterio_rpc::methods;
use serde_json::{Value, json};

use crate::halterio::Halterio;
use crate::tools::ToolDef;

const LINK: &str = "link_pull_request";
const UNLINK: &str = "unlink_pull_request";
const LIST: &str = "list_pull_requests";

fn url_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "url": { "type": "string", "description": "The GitHub pull request URL." }
        },
        "required": ["url"],
    })
}

pub(crate) fn catalog() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: LINK,
            description: "Attach a pull request to this session, for one you took over or pushed \
to: `gh pr create` attaches its own. Halterio shows it on the session's row and keeps its status \
current.",
            input_schema: url_schema(),
        },
        ToolDef {
            name: UNLINK,
            description: "Remove a pull request from this session. It won't attach itself again.",
            input_schema: url_schema(),
        },
        ToolDef {
            name: LIST,
            description: "List the pull requests attached to this session, with their last known \
state.",
            input_schema: json!({ "type": "object", "properties": {} }),
        },
    ]
}

pub(crate) fn handles(name: &str) -> bool {
    matches!(name, LINK | UNLINK | LIST)
}

pub(crate) async fn call(halterio: &Halterio, name: &str, args: Value) -> anyhow::Result<Value> {
    let chat_id = halterio
        .origin()
        .chat_id
        .clone()
        .context("this tool works only for an agent Halterio launched in a chat")?;
    if name == LIST {
        let value = halterio
            .snapshot(methods::WATCH_SIDEBAR_PREFERENCES, json!({}))
            .await?;
        let preferences: SidebarPreferencesState = serde_json::from_value(value)?;
        let links: Vec<Value> = preferences
            .pull_requests
            .iter()
            .filter(|link| link.session_id == chat_id && link.is_visible())
            .map(|link| {
                json!({
                    "url": link.url,
                    "source": link.source,
                    "state": link.summary.as_ref().map(|summary| summary.state),
                    "title": link.summary.as_ref().map(|summary| &summary.title),
                })
            })
            .collect();
        return Ok(json!({ "pullRequests": links }));
    }
    let url = args
        .get("url")
        .and_then(Value::as_str)
        .context("url is required")?;
    let params = if name == LINK {
        json!({ "op": "linkChatPullRequest", "chatId": chat_id, "url": url, "byAgent": true })
    } else {
        json!({ "op": "unlinkChatPullRequest", "chatId": chat_id, "url": url })
    };
    halterio.mutate(params).await?;
    Ok(json!({ "url": url }))
}
