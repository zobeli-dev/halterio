//! `waiting_on` (docs/design/waiting.md): the agent tells the person what
//! it is waiting on (CI, a build, a review, or the person themselves),
//! shown as a "Waiting on …" line under the conversation, with a link to
//! where they act or watch. Offered to an agent Halterio launched in a chat;
//! the chat's host stores the wait in the chat's doc.

use anyhow::Context;
use halterio_rpc::methods;
use serde_json::{Value, json};

use crate::halterio::Halterio;
use crate::tools::ToolDef;

pub(crate) const WAITING_ON: &str = "waiting_on";
/// DAN-111: a watcher that wakes this chat once, with no approval.
pub(crate) const WATCH: &str = "watch";

/// The Halterio places a link can open, `halterio://settings/<slug>`: the
/// slugs the app's Settings routes take (`SettingsSection::from_slug`).
pub const SETTINGS_PLACES: &[(&str, &str)] = &[
    (
        "computer-use",
        "Computer Use: let agents see and operate this computer",
    ),
    ("providers", "agent providers, their accounts and sign-in"),
    ("cloud", "the Cloud computer and its GitHub access"),
    ("remote-access", "pairing phones and other computers"),
    ("notifications", "notifications"),
    ("usage", "agent plan usage and limits"),
];

const DESCRIPTION: &str = "\
Show the user what you're waiting on, as a \"Waiting on …\" line under this conversation in \
Halterio: CI or a review on a pull request, a build, a deploy, a long run, or something only the \
user can do. It returns at once; it doesn't wait for anything.\n\
- `on` finishes the sentence \"Waiting on …\": \"CI on PR #314\", \"the release build\", \"you to \
turn on Computer Use\".\n\
- `needsYou: true` when you can't go on until the user acts. Say what to do in `on` and in your \
reply.\n\
- `link` is where to act or watch: the PR's checks page, the run's URL, or a Halterio place that \
opens inside the app: halterio://settings/computer-use (Computer Use), \
halterio://settings/providers (agent accounts and sign-in), halterio://settings/cloud (Cloud \
computer and GitHub), halterio://settings/remote-access (pairing), \
halterio://settings/notifications, halterio://settings/usage.\n\
Call it again to change the wait, and with `done: true` as soon as it's over (that also stops this \
conversation's watchers). A message from the user ends it too. To be woken here when the thing \
happens, use `watch` instead: it shows this line by itself.";

const WATCH_DESCRIPTION: &str = "\
Watch for something in the background and get a message in this conversation when it happens: CI \
passing or failing on a pull request, a review, a merge, a branch being pushed or a tag created \
(which can start a deploy), or a time to check back (`at`). It starts at once: it needs no approval, \
so never ask the user to approve a watcher. The user sees it as a \"Waiting on …\" line under the \
conversation (with Dismiss, which stops it).\n\
- It fires once, sends you a message here with what happened, and ends. Call `watch` again to keep \
watching. Unfired, it ends after `expiresInHours` (default 168).\n\
- `on` finishes \"Waiting on …\": \"CI on PR #314\", \"the deploy of main\".\n\
- `triggers` (any one fires it): { kind: 'pr', events: ['opened'|'pushed'|'merged'|'label_added'|\
'review_requested'|'review_submitted'|'review_comment'|'ci_failed'|'ci_passed'|'comment_command'], \
filters?: [{ field: 'author'|'title'|'body'|'base'|'head'|'labels'|'draft'|'merged'|\
'authorAssociation', op: 'equals'|'contains'|'starts_with'|'one_of'|'not_one_of'|'matches', value }] } \
(for one PR, filter `head` equals its branch) | { kind: 'git', events: ['branch_updated'|\
'tag_created'], branches?: globs, tags?: globs } | { kind: 'schedule', preset: 'once', at: RFC 3339, \
tz: IANA zone }. Or pass `at` alone for a time to check back. Pull request and git triggers watch \
this conversation's project repo; pull requests are polled every few minutes.\n\
- `note`: what to do when it fires; it comes back to you in the message.\n\
For something recurring, or that should start its own session, propose an automation with \
create_automation instead (that one needs the user's approval).";

pub(crate) fn catalog() -> Vec<ToolDef> {
    vec![watch_tool(), ToolDef {
        name: WAITING_ON,
        description: DESCRIPTION,
        input_schema: json!({
            "type": "object",
            "properties": {
                "on": {
                    "type": "string",
                    "description": "Finishes \"Waiting on …\", one short line: \"CI on PR #314\"."
                },
                "needsYou": {
                    "type": "boolean",
                    "description": "The user has to do something before you can go on."
                },
                "link": {
                    "type": "string",
                    "description": "An http(s) URL, or a halterio://settings/<page> place in the app."
                },
                "done": {
                    "type": "boolean",
                    "description": "The wait is over: clear the line."
                }
            }
        }),
    }]
}

fn watch_tool() -> ToolDef {
    ToolDef {
        name: WATCH,
        description: WATCH_DESCRIPTION,
        input_schema: json!({
            "type": "object",
            "properties": {
                "on": {
                    "type": "string",
                    "description": "Finishes \"Waiting on …\", one short line: \"CI on PR #314\"."
                },
                "triggers": {
                    "type": "array",
                    "items": { "type": "object" },
                    "description": "pr, git or one-time schedule triggers; any one fires the watcher."
                },
                "at": {
                    "type": "string",
                    "description": "RFC 3339 time to check back, instead of (or besides) triggers."
                },
                "link": {
                    "type": "string",
                    "description": "Where the user can watch it: the PR's checks page, the deploy's URL."
                },
                "note": {
                    "type": "string",
                    "description": "What to do when it fires; it comes back to you in the message."
                },
                "expiresInHours": {
                    "type": "integer",
                    "description": "End it unfired after this many hours (1–720, default 168)."
                }
            },
            "required": ["on"]
        }),
    }
}

pub(crate) fn handles(name: &str) -> bool {
    name == WAITING_ON || name == WATCH
}

pub(crate) async fn call(halterio: &Halterio, name: &str, args: Value) -> anyhow::Result<Value> {
    if name == WATCH {
        return watch(halterio, args).await;
    }
    let chat_id = halterio
        .origin()
        .chat_id
        .clone()
        .context("waiting_on works only for an agent Halterio launched in a chat")?;
    let params = params(&chat_id, &args)?;
    let done = params["ended"] == json!(true);
    let reply = halterio.call(methods::SET_CHAT_WAITING, params).await?;
    let waiting = reply
        .get("waiting")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Ok(json!({
        "waiting": waiting,
        "next": if done {
            "The line is gone. Carry on."
        } else {
            "The user sees the line under the conversation. Call waiting_on with done: true when \
             the wait is over; ending your turn doesn't clear it."
        },
    }))
}

async fn watch(halterio: &Halterio, args: Value) -> anyhow::Result<Value> {
    let chat_id = halterio
        .origin()
        .chat_id
        .clone()
        .context("watch works only for an agent Halterio launched in a chat")?;
    let params = watch_params(&chat_id, &args)?;
    let reply = halterio.call(methods::START_WATCHER, params).await?;
    let automation = &reply["automation"];
    Ok(json!({
        "watching": true,
        "watcherId": automation["id"],
        "expiresAt": automation["watcher"]["expiresAt"],
        "next": "It's running now; no approval is needed, so don't ask the user for one. They see \
                 a \"Waiting on …\" line under the conversation. You'll get a message here when \
                 it fires; you can end your turn. waiting_on with done: true stops it.",
    }))
}

/// The `StartWatcher` params for the tool's arguments.
fn watch_params(chat_id: &str, args: &Value) -> anyhow::Result<Value> {
    let text = |key: &str| {
        args.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|t| !t.is_empty())
    };
    let on = text("on").context("say what you're watching for in `on`")?;
    let mut triggers = match args.get("triggers") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(list)) => list.clone(),
        Some(_) => anyhow::bail!("triggers is a list of trigger objects"),
    };
    if let Some(at) = text("at") {
        triggers.push(json!({ "kind": "schedule", "preset": "once", "at": at, "tz": "UTC" }));
    }
    anyhow::ensure!(
        !triggers.is_empty(),
        "say what to watch for: `triggers` (a pr or git event), or `at` for a time to check back"
    );
    if let Some(link) = text("link") {
        halterio_doc::check_link(link).map_err(anyhow::Error::msg)?;
    }
    Ok(json!({
        "chatId": chat_id,
        "on": on,
        "link": text("link"),
        "triggers": triggers,
        "note": text("note"),
        "expiresInHours": args.get("expiresInHours").and_then(Value::as_i64),
    }))
}

/// The `SetChatWaiting` params for the tool's arguments.
fn params(chat_id: &str, args: &Value) -> anyhow::Result<Value> {
    let text = |key: &str| args.get(key).and_then(Value::as_str).map(str::trim);
    if args.get("done").and_then(Value::as_bool) == Some(true) {
        return Ok(json!({ "chatId": chat_id, "ended": true }));
    }
    let on = text("on")
        .filter(|on| !on.is_empty())
        .context("say what you're waiting on in `on`, or pass done: true to clear the line")?;
    if let Some(link) = text("link").filter(|l| !l.is_empty()) {
        halterio_doc::check_link(link).map_err(anyhow::Error::msg)?;
        if let Some(place) = link.strip_prefix("halterio://settings/") {
            let place = place.trim_end_matches('/');
            anyhow::ensure!(
                SETTINGS_PLACES.iter().any(|(slug, _)| *slug == place),
                "Halterio has no settings place {place:?}; use one of: {}",
                SETTINGS_PLACES
                    .iter()
                    .map(|(slug, what)| format!("halterio://settings/{slug} ({what})"))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
    }
    Ok(json!({
        "chatId": chat_id,
        "on": on,
        "needsYou": args.get("needsYou").and_then(Value::as_bool).unwrap_or(false),
        "link": text("link").filter(|l| !l.is_empty()),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn params_carry_the_wait_or_its_end() {
        let wait = params(
            "c1",
            &json!({"on": " CI on PR #3 ", "link": "https://github.com/o/r/pull/3/checks"}),
        )
        .unwrap();
        assert_eq!(
            wait,
            json!({"chatId": "c1", "on": "CI on PR #3", "needsYou": false,
                   "link": "https://github.com/o/r/pull/3/checks"})
        );
        let done = params("c1", &json!({"done": true, "on": "ignored"})).unwrap();
        assert_eq!(done, json!({"chatId": "c1", "ended": true}));
        assert!(params("c1", &json!({})).is_err());
    }

    #[test]
    fn a_halterio_link_names_a_real_place() {
        let ok = params(
            "c1",
            &json!({"on": "you", "needsYou": true, "link": "halterio://settings/computer-use"}),
        )
        .unwrap();
        assert_eq!(ok["needsYou"], json!(true));
        let error = params(
            "c1",
            &json!({"on": "you", "link": "halterio://settings/nope"}),
        )
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("halterio://settings/computer-use"),
            "{error}"
        );
        assert!(params("c1", &json!({"on": "you", "link": "ftp://x"})).is_err());
    }

    #[test]
    fn watch_params_take_triggers_or_a_time() {
        let pr = json!({"kind": "pr", "events": ["ci_passed"],
                        "filters": [{"field": "head", "op": "equals", "value": "fix/x"}]});
        let p = watch_params(
            "c1",
            &json!({"on": " CI on PR #3 ", "triggers": [pr.clone()], "at": "2026-11-27T09:00:00Z",
                    "note": "merge it", "expiresInHours": 24}),
        )
        .unwrap();
        assert_eq!(p["chatId"], json!("c1"));
        assert_eq!(p["on"], json!("CI on PR #3"));
        assert_eq!(p["triggers"][0], pr);
        assert_eq!(
            p["triggers"][1],
            json!({"kind": "schedule", "preset": "once", "at": "2026-11-27T09:00:00Z", "tz": "UTC"})
        );
        assert_eq!(p["note"], json!("merge it"));
        assert_eq!(p["expiresInHours"], json!(24));
        // Nothing to watch for, or nothing to show.
        assert!(watch_params("c1", &json!({"on": "CI"})).is_err());
        assert!(watch_params("c1", &json!({"at": "2026-11-27T09:00:00Z"})).is_err());
        assert!(
            watch_params("c1", &json!({"on": "CI", "at": "2026-11-27T09:00:00Z", "link": "ftp://x"}))
                .is_err()
        );
    }

    #[test]
    fn the_watch_tool_says_it_needs_no_approval() {
        assert!(WATCH_DESCRIPTION.contains("needs no approval"));
        assert!(WATCH_DESCRIPTION.contains("never ask the user to approve"));
    }

    #[test]
    fn the_description_names_every_place() {
        for (slug, _) in SETTINGS_PLACES {
            assert!(
                DESCRIPTION.contains(&format!("halterio://settings/{slug}")),
                "{slug}"
            );
        }
    }
}
