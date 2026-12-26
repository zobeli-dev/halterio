//! The session's own pull requests, read and reviewed through Halterio
//! (review F2-2, `halterio_proto::run_pull_requests`).
//!
//! A Read only or Can edit run has no GitHub login of its own: no `gh`, no
//! token. These tools ask the engine, which uses the person's and decides
//! which pull requests the session may reach: the one whose event started
//! its automation run, and the ones attached to it or to a session it
//! started. The `pullRequest` argument only picks among them. Offered only
//! to an agent Halterio launched in a chat.

use anyhow::Context;
use halterio_proto::run_pull_requests::{
    CHECKS_TOOL, COMMENTS_TOOL, DIFF_TOOL, LIST_TOOL, PullRequestAction, REVIEW_TOOL, VIEW_TOOL,
};
use halterio_rpc::methods;
use serde_json::{Value, json};

use crate::halterio::Halterio;
use crate::tools::ToolDef;

fn pull_request_property() -> Value {
    json!({
        "type": ["string", "integer"],
        "description": "Which of this session's pull requests: its number or URL. Leave it out when the session has one."
    })
}

fn schema(extra: Value) -> Value {
    let mut properties = json!({ "pullRequest": pull_request_property() });
    if let (Some(map), Some(more)) = (properties.as_object_mut(), extra.as_object()) {
        map.extend(more.clone());
    }
    json!({ "type": "object", "properties": properties })
}

pub(crate) fn catalog() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: VIEW_TOOL,
            description: "Read this session's pull request: title, description, state, branches, \
head commit, changed files and which checks fail. Works without a GitHub login: Halterio reads it \
for you. Only the pull request that started this automation run, or one attached to this session.",
            input_schema: schema(json!({})),
        },
        ToolDef {
            name: DIFF_TOOL,
            description: "Read this session's pull request's diff, 100 KB at a time: pass \
`nextOffset` back as `offset` for the rest, or `path` for one file's part.",
            input_schema: schema(json!({
                "path": { "type": "string", "description": "Only this file's part (its path in the repository)." },
                "offset": { "type": "integer", "minimum": 0, "description": "Where to continue, from the last answer's nextOffset." }
            })),
        },
        ToolDef {
            name: CHECKS_TOOL,
            description: "Read the checks on this session's pull request, with the end of each \
failing GitHub Actions job's log (up to three).",
            input_schema: schema(json!({
                "logs": { "type": "boolean", "description": "Include the failing jobs' logs (default true)." }
            })),
        },
        ToolDef {
            name: COMMENTS_TOOL,
            description: "Read the comments, reviews and review threads on this session's pull \
request.",
            input_schema: schema(json!({})),
        },
        ToolDef {
            name: LIST_TOOL,
            description: "List the 50 most recently updated pull requests in the repository this \
session works in: number, title, state, author and dates.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "state": {
                        "type": "string",
                        "enum": ["open", "closed", "merged", "all"],
                        "description": "Which ones (default open). merged: closed by a merge."
                    }
                }
            }),
        },
        ToolDef {
            name: REVIEW_TOOL,
            description: "Post your review on the pull request that started this automation \
run: one review per run, so put everything in it. Only for an automation set to review pull \
requests. `event` is comment or request_changes (a run never approves). A summary of up to 20000 \
bytes, and up to 30 line comments of up to 4000 bytes each, on lines the diff shows.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pullRequest": pull_request_property(),
                    "event": { "type": "string", "enum": ["comment", "request_changes"] },
                    "body": { "type": "string", "description": "The review's summary." },
                    "comments": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "path": { "type": "string", "description": "The file's path in the repository." },
                                "line": { "type": "integer", "minimum": 1, "description": "The line in the file's new version (old version with side LEFT)." },
                                "side": { "type": "string", "enum": ["RIGHT", "LEFT"] },
                                "body": { "type": "string" }
                            },
                            "required": ["path", "line", "body"]
                        }
                    }
                },
                "required": ["event"]
            }),
        },
    ]
}

pub(crate) fn handles(name: &str) -> bool {
    PullRequestAction::of_tool(name).is_some()
}

/// The `PullRequestTool` parameters a call of tool `name` with `args` sends.
fn params(halterio: &Halterio, name: &str, args: &Value) -> anyhow::Result<Value> {
    let action = PullRequestAction::of_tool(name).context("not a pull request tool")?;
    let mut params = json!({ "action": action, "agentOrigin": halterio.agent_origin() });
    match args.get("pullRequest") {
        Some(Value::String(text)) => params["pullRequest"] = json!(text),
        Some(Value::Number(number)) => params["pullRequest"] = json!(number.to_string()),
        _ => {}
    }
    for key in ["path", "offset", "logs", "state"] {
        if let Some(value) = args.get(key).filter(|value| !value.is_null()) {
            params[key] = value.clone();
        }
    }
    if action == PullRequestAction::Review {
        let event = match args.get("event").and_then(Value::as_str) {
            Some("comment") => "comment",
            Some("request_changes" | "requestChanges") => "requestChanges",
            _ => anyhow::bail!("event is comment or request_changes"),
        };
        params["review"] = json!({
            "event": event,
            "body": args.get("body").and_then(Value::as_str).unwrap_or_default(),
            "comments": args.get("comments").cloned().unwrap_or_else(|| json!([])),
        });
    }
    Ok(params)
}

pub(crate) async fn call(halterio: &Halterio, name: &str, args: Value) -> anyhow::Result<Value> {
    halterio
        .origin()
        .chat_id
        .as_ref()
        .context("this tool works only for an agent Halterio launched in a chat")?;
    let params = params(halterio, name, &args)?;
    halterio.call(methods::PULL_REQUEST_TOOL, params).await
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::halterio::Origin;
    use halterio_rpc::{RpcError, RpcReply, RpcService};

    #[derive(Default)]
    struct Recorder(Mutex<Vec<(String, Value)>>);

    #[async_trait::async_trait]
    impl RpcService for Recorder {
        async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
            self.0.lock().unwrap().push((method.to_owned(), params));
            Ok(RpcReply::Value(json!({ "ok": true })))
        }
    }

    #[test]
    fn every_pull_request_tool_is_offered() {
        let names: Vec<&str> = catalog().iter().map(|tool| tool.name).collect();
        for tool in halterio_proto::run_pull_requests::TOOLS {
            assert!(names.contains(&tool), "{tool}");
            assert!(handles(tool));
        }
        use halterio_proto::run_pull_requests::{
            REVIEW_BODY_BYTES, REVIEW_COMMENT_BYTES, REVIEW_COMMENTS,
        };
        let review = catalog()
            .into_iter()
            .find(|tool| tool.name == REVIEW_TOOL)
            .unwrap();
        for limit in [REVIEW_BODY_BYTES, REVIEW_COMMENTS, REVIEW_COMMENT_BYTES] {
            assert!(review.description.contains(&limit.to_string()), "{limit}");
        }
    }

    /// The calls name their session and reach the engine through the
    /// agent token's scope (`agent_scope`).
    #[tokio::test]
    async fn the_tools_ask_the_engine_for_the_sessions_own_pull_request() {
        let recorder = Arc::new(Recorder::default());
        let halterio = Halterio::with_client(
            halterio_rpc::memory_client(recorder.clone()),
            Origin {
                chat_id: Some("run-chat".into()),
                device_id: None,
            },
        );
        call(
            &halterio,
            DIFF_TOOL,
            json!({ "pullRequest": 12, "offset": 100 }),
        )
        .await
        .unwrap();
        call(
            &halterio,
            REVIEW_TOOL,
            json!({ "event": "request_changes", "body": "Please fix",
                "comments": [{ "path": "src/a.rs", "line": 3, "body": "here" }] }),
        )
        .await
        .unwrap();
        let approve = call(
            &halterio,
            REVIEW_TOOL,
            json!({ "event": "approve", "body": "ok" }),
        )
        .await;
        assert!(approve.is_err(), "a run never approves");
        let calls = recorder.0.lock().unwrap().clone();
        assert_eq!(calls.len(), 2);
        for (method, params) in &calls {
            assert_eq!(method, methods::PULL_REQUEST_TOOL);
            assert_eq!(params["agentOrigin"]["chatId"], "run-chat");
            assert!(halterio_rpc::agent_scope::allowed(method, params));
            let parsed: halterio_proto::run_pull_requests::PullRequestToolParams =
                serde_json::from_value(params.clone()).unwrap();
            assert!(parsed.action == PullRequestAction::Diff || parsed.review.is_some());
        }
        assert_eq!(calls[0].1["pullRequest"], "12");
        assert_eq!(calls[0].1["offset"], 100);
        assert_eq!(calls[1].1["review"]["event"], "requestChanges");
    }
}
