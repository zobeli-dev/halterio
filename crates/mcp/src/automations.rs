//! Automation tools (docs/design/automations.md §4.8): every harness can
//! list, inspect and run automations, and propose new ones or changes. A
//! proposal never takes effect directly: the person approves it with a diff
//! in the app (or from a paired device with `admin`). An automation run's
//! own agent also gets `report_result` and `reschedule_automation`.

use anyhow::{Context, bail};
use serde_json::{Value, json};

use crate::halterio::Halterio;
use crate::tools::ToolDef;

pub(crate) const LIST: &str = "list_automations";
pub(crate) const GET: &str = "get_automation";
pub(crate) const RUNS: &str = "list_automation_runs";
pub(crate) const RUN: &str = "run_automation";
pub(crate) const CREATE: &str = "create_automation";
pub(crate) const UPDATE: &str = "update_automation";
pub(crate) const MEMORY: &str = "update_automation_memory";
pub(crate) const REPORT: &str = "report_result";
pub(crate) const RESCHEDULE: &str = "reschedule_automation";

/// Set by the engine on an automation run's agent.
const AUTOMATION_RUN_ENV: &str = "HALTERIO_AUTOMATION_RUN";

pub(crate) fn in_automation_run() -> bool {
    std::env::var_os(AUTOMATION_RUN_ENV).is_some_and(|v| !v.is_empty())
}

/// Tools only an automation run's agent sees.
pub(crate) fn run_only(name: &str) -> bool {
    // The memory too: an agent writes only its own automation's
    // (security audit 2026-12-05, AG-6).
    matches!(name, REPORT | RESCHEDULE | MEMORY)
}

const SCHEMA_HELP: &str = "An automation: { name, projectId, enabled?, triggers: [ \
{ kind: 'schedule', preset: 'once'|'hourly'|'daily'|'weekdays'|'weekly'|'monthly'|'cron', \
time?: 'HH:MM', minute?, days?: ['mon',…], dayOfMonth?, at?: RFC 3339 (once), cron?: '5 fields', \
tz: IANA zone } | { kind: 'git', events: ['branch_updated'|'tag_created'], branches?: globs, \
tags?: globs } | { kind: 'pr', events: ['opened'|'pushed'|'merged'|'label_added'|'review_requested'|\
'review_submitted'|'review_comment'|'ci_failed'|'ci_passed'|'comment_command'], filters?: \
[{ field: 'author'|'title'|'body'|'base'|'head'|'labels'|'draft'|'merged'|'authorAssociation', \
op: 'equals'|'contains'|'starts_with'|'one_of'|'not_one_of'|'matches', value }] } | { kind: 'linear', team?: key or name, project?, labels? } (new Linear issues; the user connects Linear) | { kind: 'folder', path: absolute or '~/…' existing folder, pattern?: file-name glob, recursive? } (a new file landing there; the run gets its path as {{file.path}} and {{file.name}}, never its content; {{file.path}} is cut at 200 characters, the event block has the whole path) | { kind: 'automation', automationId, outcomes?: ['done'|'blocked'|'no_action'|'unknown'] } (after another automation on this device settles with one of these results, default ['done']; the run gets {{previous.name}}, {{previous.outcome}}, {{previous.summary}}, {{previous.branch}}, {{previous.chat}}; no loops, at most 5 deep) | { kind: 'webhook' } (a call from outside, which the user makes on this computer with `halterio automations deliver`; the run gets its body in the event block as data, and {{webhook.event}}; Halterio picks its id, and only the user sets its signing key, on the page) | { kind: 'manual' } ], \
action: { kind?: 'new_chat'|'message_chat', chat?, harness, model?, reasoning?, prompt (a template: \
{{project.name}}, {{branch}}, {{pr.number}}, {{pr.title}}, {{pr.url}}, {{pr.base}}, {{pr.head}}, \
{{run.scheduledFor}}, {{run.isCatchUp}}, {{lastRun.summary}}), skill?, checkout?: 'worktree'|'local', \
sandbox?: 'read-only'|'workspace-write'|'danger-full-access', autoApprove? } \
(where the agent can't hold the sandbox level, as on Windows, the automation waits until the user chooses \
Full access on its page; you can't choose it for them), preflight?: \
{ kind: 'no_new_commits' } | { kind: 'no_open_prs_matching', filters } | { kind: 'script', command }, \
policy?: { maxConcurrent, queueDepth, maxRunsPerHour, timeoutMinutes, catchUp: 'latest'|'none', \
quietHours?: { start, end } }, delivery?: { notify: 'findings'|'always'|'failure'|'success'|'never', \
autoArchiveNoAction }, memory?, allowSelfReschedule?, stopWhen?: plain words (after each run a model checks \
the run's report; once met, the automation turns itself off; needs a schedule or event trigger), tools?: [{ kind: 'slack'|'linear'|'sentry'|'notion'|'custom', \
name, command, args, env?: { KEY: secretRef } }] (MCP servers the runs get. For a token, get a secretRef from request_secret and pass it as the env value; Halterio swaps in the value on approval. Or leave it for the user to enter) }. Resolve times like 'in two weeks' to an \
absolute time yourself and confirm it with the user first.";

pub(crate) fn catalog() -> Vec<ToolDef> {
    let automation_key = || json!({ "type": "string", "description": "Automation id, unique id prefix, or exact name." });
    let device = || json!({ "type": "string", "description": "The device that owns the automation (id or exact name). Omit for this one." });
    vec![
        ToolDef {
            name: LIST,
            description: "List automations on a device: agent runs that start on a schedule, a git or pull request event, a Linear issue, a new file in a folder, another automation finishing, or Run now. Shows each one's triggers in plain words, next run, last outcome and Error state.",
            input_schema: json!({ "type": "object", "properties": { "device": device() } }),
        },
        ToolDef {
            name: GET,
            description: "One automation's full definition, its state, and its memory notes.",
            input_schema: json!({
                "type": "object",
                "properties": { "automation": automation_key(), "device": device() },
                "required": ["automation"],
            }),
        },
        ToolDef {
            name: RUNS,
            description: "An automation's run history, newest first, with skip reasons (\"why did it do nothing this morning?\"), outcomes, summaries and chats.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "automation": automation_key(),
                    "status": { "type": "string", "enum": ["queued", "skipped", "running", "awaitingInput", "settled", "failed", "cancelled", "timedOut"] },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100 },
                    "device": device(),
                },
                "required": ["automation"],
            }),
        },
        ToolDef {
            name: RUN,
            description: "Run an automation now (skips its preflight). Optional text is passed to the run as data, not instructions.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "automation": automation_key(),
                    "text": { "type": "string" },
                    "device": device(),
                },
                "required": ["automation"],
            }),
        },
        ToolDef {
            name: CREATE,
            description: concat!(
                "Propose a new automation. It does not take effect until the user approves it on Halterio's Automations page, ",
                "which shows them the triggers, permissions, preflight and prompt. Tell the user it is waiting for approval there. ",
                "To be told in this conversation when something happens once (CI, a review, a merge, a push that deploys, a time to check back), ",
                "use the `watch` tool instead: it starts at once, with no approval. ",
                "Prefer a worktree checkout and the default permissions; ask the prompt to report no_action when there is nothing to do."
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "automation": { "type": "object", "description": SCHEMA_HELP },
                    "note": { "type": "string", "description": "Why, shown to the user next to the diff." },
                    "device": device(),
                },
                "required": ["automation"],
            }),
        },
        ToolDef {
            name: UPDATE,
            description: "Propose a change to an automation as a JSON merge patch over its definition (see get_automation). Like create_automation, it waits for the user's approval.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "automation": automation_key(),
                    "patch": { "type": "object", "description": "JSON merge patch (RFC 7396). Lists replace whole." },
                    "note": { "type": "string" },
                    "device": device(),
                },
                "required": ["automation", "patch"],
            }),
        },
        ToolDef {
            name: MEMORY,
            description: "Replace this automation's memory notes (MEMORY.md, at most 16 KiB): what its next run should know. Keep them short and current; summarize instead of appending forever. Only the automation this run belongs to; omit automation.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "automation": automation_key(),
                    "content": { "type": "string" },
                },
                "required": ["content"],
            }),
        },
        ToolDef {
            name: REPORT,
            description: "Report this automation run's result, once, when you finish. status: done (you found or changed something; summarize it), no_action (checked, nothing to do; the run is archived quietly), blocked (a person must decide; say what), failed (you couldn't do the job; say why). The summary (at most 2 KB) is what the user reads in the inbox.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "status": { "type": "string", "enum": ["done", "no_action", "blocked", "failed"] },
                    "summary": { "type": "string" },
                },
                "required": ["status", "summary"],
            }),
        },
        ToolDef {
            name: RESCHEDULE,
            description: "Move this automation's next run to another time (RFC 3339, within 31 days), when the automation allows it. It can't change triggers, the prompt or permissions.",
            input_schema: json!({
                "type": "object",
                "properties": { "at": { "type": "string", "description": "RFC 3339 time, e.g. 2026-11-02T09:00:00+01:00" } },
                "required": ["at"],
            }),
        },
    ]
}

pub(crate) fn handles(name: &str) -> bool {
    matches!(
        name,
        LIST | GET | RUNS | RUN | CREATE | UPDATE | MEMORY | REPORT | RESCHEDULE
    )
}

async fn target(halterio: &Halterio, args: &Value, mut params: Value) -> anyhow::Result<Value> {
    if let Some(device) = args.get("device").and_then(Value::as_str) {
        let id = halterio.resolve_device_id(Some(device)).await?;
        if id != halterio.local_device_id().await? {
            params["targetDeviceId"] = json!(id);
        }
    }
    Ok(params)
}

async fn snapshot(halterio: &Halterio, args: &Value) -> anyhow::Result<Value> {
    let params = target(halterio, args, json!({})).await?;
    halterio
        .call(halterio_rpc::methods::LIST_AUTOMATIONS, params)
        .await
}

/// Id, unique id prefix, or exact (case-insensitive) name.
fn resolve(snapshot: &Value, key: &str) -> anyhow::Result<Value> {
    let key = key.trim();
    let all = snapshot["automations"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let id_of = |v: &Value| {
        v["automation"]["id"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    };
    if let Some(found) = all.iter().find(|v| id_of(v) == key) {
        return Ok(found.clone());
    }
    let matches: Vec<&Value> = all
        .iter()
        .filter(|v| {
            id_of(v).starts_with(key)
                || v["automation"]["name"]
                    .as_str()
                    .is_some_and(|n| n.eq_ignore_ascii_case(key))
        })
        .collect();
    match matches.as_slice() {
        [one] => Ok((*one).clone()),
        [] => bail!("no automation matches {key:?} (see list_automations)"),
        _ => bail!("{key:?} matches several automations; use an id"),
    }
}

/// Triggers as the schema above writes them: a webhook travels as a Run
/// now trigger with a `webhook` field (so older builds read it), and an
/// agent reads `{ kind: 'webhook', hookId, signed? }`.
fn agent_triggers(triggers: &Value) -> Value {
    let Some(list) = triggers.as_array() else {
        return triggers.clone();
    };
    Value::Array(
        list.iter()
            .map(|t| match t.get("webhook") {
                Some(w) if t["kind"] == "manual" && w.is_object() => {
                    let mut out = json!({ "kind": "webhook", "hookId": w["hookId"] });
                    if w["signed"] == json!(true) {
                        out["signed"] = json!(true);
                    }
                    out
                }
                _ => t.clone(),
            })
            .collect(),
    )
}

/// The automation as an agent reads it ([`agent_triggers`]).
fn agent_automation(a: &Value) -> Value {
    let mut a = a.clone();
    if let Some(triggers) = a.get("triggers").map(agent_triggers) {
        a["triggers"] = triggers;
    }
    a
}

fn summarize(view: &Value) -> Value {
    let a = &view["automation"];
    json!({
        "id": a["id"],
        "name": a["name"],
        "enabled": a["enabled"],
        "projectId": a["projectId"],
        "project": view["projectName"],
        "triggers": agent_triggers(&a["triggers"]),
        "harness": a["action"]["harness"],
        "nextRunAt": view["nextRunAt"],
        "lastRun": view["lastRun"].as_object().map(|r| json!({
            "status": r.get("status"),
            "outcome": r.get("outcome"),
            "summary": r.get("summary"),
            "skipReason": r.get("skipReason"),
            "createdAt": r.get("createdAt"),
        })),
        "error": view["error"],
        "stopWhen": a["stopWhen"],
        "stopped": view["stopped"],
        "running": view["running"],
        "queued": view["queued"],
    })
}

pub(crate) async fn call(halterio: &Halterio, name: &str, args: Value) -> anyhow::Result<Value> {
    use halterio_rpc::methods;
    let key = || -> anyhow::Result<String> {
        args.get("automation")
            .and_then(Value::as_str)
            .map(str::to_string)
            .context("automation is required")
    };
    match name {
        LIST => {
            let snapshot = snapshot(halterio, &args).await?;
            let list: Vec<Value> = snapshot["automations"]
                .as_array()
                .into_iter()
                .flatten()
                .map(summarize)
                .collect();
            Ok(json!({
                "automations": list,
                "pendingApproval": snapshot["pending"].as_array().map(|p| p.len()).unwrap_or(0),
            }))
        }
        GET => {
            let snapshot = snapshot(halterio, &args).await?;
            let view = resolve(&snapshot, &key()?)?;
            let id = view["automation"]["id"].clone();
            let memory = if view["automation"]["memory"] == json!(true) {
                let params = target(halterio, &args, json!({ "id": id })).await?;
                halterio
                    .call(methods::GET_AUTOMATION_MEMORY, params)
                    .await
                    .ok()
                    .map(|m| m["content"].clone())
            } else {
                None
            };
            Ok(
                json!({ "automation": agent_automation(&view["automation"]), "state": summarize(&view), "memory": memory }),
            )
        }
        RUNS => {
            let snapshot = snapshot(halterio, &args).await?;
            let view = resolve(&snapshot, &key()?)?;
            let mut params = json!({
                "id": view["automation"]["id"],
                "limit": args.get("limit").and_then(Value::as_u64).unwrap_or(20).min(100),
            });
            if let Some(status) = args.get("status") {
                params["status"] = status.clone();
            }
            let params = target(halterio, &args, params).await?;
            halterio.call(methods::LIST_AUTOMATION_RUNS, params).await
        }
        RUN => {
            let snapshot = snapshot(halterio, &args).await?;
            let view = resolve(&snapshot, &key()?)?;
            let params = target(
                halterio,
                &args,
                json!({
                    "id": view["automation"]["id"],
                    "text": args.get("text"),
                    "source": "an agent",
                    "agentOrigin": halterio.agent_origin(),
                }),
            )
            .await?;
            halterio.call(methods::RUN_AUTOMATION, params).await
        }
        CREATE | UPDATE => {
            let mut params = json!({
                "chatId": halterio.origin().chat_id,
                "note": args.get("note"),
            });
            if name == CREATE {
                let automation = args
                    .get("automation")
                    .cloned()
                    .context("automation is required")?;
                anyhow::ensure!(automation.is_object(), "automation must be an object");
                params["automation"] = automation;
            } else {
                let snapshot = snapshot(halterio, &args).await?;
                let view = resolve(&snapshot, &key()?)?;
                params["automationId"] = view["automation"]["id"].clone();
                params["patch"] = args.get("patch").cloned().context("patch is required")?;
            }
            let params = target(halterio, &args, params).await?;
            let change = halterio
                .call(methods::PROPOSE_AUTOMATION_CHANGE, params)
                .await?;
            Ok(json!({
                "pendingChangeId": change["id"],
                "status": "waiting for the user's approval in Halterio",
                "automation": change["proposed"],
            }))
        }
        MEMORY => {
            let content = args
                .get("content")
                .and_then(Value::as_str)
                .context("content is required")?;
            // The engine takes an agent's write only for the automation whose
            // run this chat is (security audit 2026-12-05, AG-6).
            let mut params = json!({ "content": content, "chatId": halterio.origin().chat_id });
            match args.get("automation").and_then(Value::as_str) {
                Some(key) => {
                    let snapshot = snapshot(halterio, &args).await?;
                    params["id"] = resolve(&snapshot, key)?["automation"]["id"].clone();
                }
                None => {
                    halterio
                        .origin()
                        .chat_id
                        .as_ref()
                        .context("name the automation")?;
                }
            }
            halterio
                .call(methods::SET_AUTOMATION_MEMORY, params)
                .await?;
            Ok(json!({ "saved": true }))
        }
        REPORT => {
            let chat = halterio
                .origin()
                .chat_id
                .clone()
                .context("report_result is only for automation runs")?;
            let run = halterio
                .call(
                    methods::REPORT_AUTOMATION_RESULT,
                    json!({
                        "chatId": chat,
                        "status": args.get("status").cloned().unwrap_or(Value::Null),
                        "summary": args.get("summary").and_then(Value::as_str).unwrap_or_default(),
                    }),
                )
                .await?;
            Ok(json!({ "recorded": true, "outcome": run["outcome"] }))
        }
        RESCHEDULE => {
            let chat = halterio
                .origin()
                .chat_id
                .clone()
                .context("only an automation run can reschedule its automation")?;
            let at = args
                .get("at")
                .and_then(Value::as_str)
                .context("at is required")?;
            let run = halterio
                .call(
                    methods::RESCHEDULE_AUTOMATION,
                    json!({ "chatId": chat, "at": at }),
                )
                .await?;
            Ok(json!({ "rescheduled": true, "notes": run["notes"] }))
        }
        other => bail!("unknown tool {other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_by_id_prefix_and_name() {
        let snapshot = json!({ "automations": [
            { "automation": { "id": "aut_abc", "name": "Nightly audit" } },
            { "automation": { "id": "aut_abd", "name": "Fix CI" } },
        ]});
        assert_eq!(
            resolve(&snapshot, "aut_abc").unwrap()["automation"]["name"],
            "Nightly audit"
        );
        assert_eq!(
            resolve(&snapshot, "fix ci").unwrap()["automation"]["id"],
            "aut_abd"
        );
        assert!(resolve(&snapshot, "aut_ab").is_err(), "ambiguous");
        assert!(resolve(&snapshot, "nope").is_err());
    }

    /// H15: an agent reads a webhook as `kind: 'webhook'`, never its key
    /// (which no view has), and what it writes parses back to one.
    #[test]
    fn an_agent_reads_a_webhook_as_the_schema_writes_it() {
        use halterio_proto::automations::{Trigger, WebhookTrigger};
        let wire = serde_json::to_value(vec![
            Trigger::Webhook(WebhookTrigger {
                hook_id: "whk_1".into(),
                signed: true,
            }),
            Trigger::Manual,
        ])
        .unwrap();
        let shown = agent_triggers(&wire);
        assert_eq!(
            shown,
            json!([{ "kind": "webhook", "hookId": "whk_1", "signed": true }, { "kind": "manual" }])
        );
        let back: Vec<Trigger> = serde_json::from_value(shown).unwrap();
        assert!(matches!(&back[0], Trigger::Webhook(w) if w.hook_id == "whk_1"));
        assert_eq!(back[1], Trigger::Manual);
        assert!(SCHEMA_HELP.contains("{ kind: 'webhook' }"));
        let a = agent_automation(&json!({ "id": "aut_1", "triggers": wire }));
        assert_eq!(a["triggers"][0]["kind"], "webhook");
    }

    #[test]
    fn every_tool_is_handled() {
        for tool in catalog() {
            assert!(handles(tool.name), "{}", tool.name);
        }
        assert!(run_only(REPORT) && run_only(RESCHEDULE) && run_only(MEMORY) && !run_only(LIST));
    }
}
