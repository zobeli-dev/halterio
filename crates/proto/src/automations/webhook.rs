//! The webhook trigger (H15; the local receive, HB2 of
//! docs/design/halterio-bot.md): something outside Halterio calls an
//! automation, here through `halterio automations deliver` on the computer
//! the automation belongs to. No port is opened (automations.md §5).
//!
//! - The hook id is public (`whk_…`, the future URL's path); the engine
//!   picks it, never a client or an agent.
//! - The signing key is a secret. It lives only in the engine's private
//!   `automation-secrets.json`; no view, run, journal, log line or RPC
//!   answer carries it. A client makes one ([`new_key`]), shows it to the
//!   person once and hands it to the engine (`SetAutomationWebhookKey`,
//!   never over the account relay). [`WebhookTrigger::signed`] says one is
//!   stored.
//! - The body is information, never instructions: the run gets it inside
//!   its `<automation-event>` block, nothing from it in the prompt.
//!
//! On the wire a webhook trigger reads as a Run now trigger with a
//! `webhook` field (`wire.rs`), so a build from before it still parses a
//! newer engine's automations and runs.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// The signing key's slot in the engine's tool secrets (never a tool name).
pub const WEBHOOK_SECRET_KEY: &str = "__webhook";
/// A bigger body is refused before it is read.
pub const MAX_WEBHOOK_BODY: usize = 256 * 1024;
/// Calls kept per automation (metadata only, never a body).
pub const MAX_WEBHOOK_CALLS: usize = 50;
/// Calls an [`super::AutomationView`] carries, newest first.
pub const MAX_VIEW_CALLS: usize = 20;
pub const HOOK_PREFIX: &str = "whk_";
/// `sha256=<hex>`: HMAC-SHA256 of the raw body with the signing key.
pub const SIGNATURE_HEADER: &str = "X-Halterio-Signature-256";
/// GitHub's name for the same signature, so a GitHub webhook can call it.
pub const GITHUB_SIGNATURE_HEADER: &str = "X-Hub-Signature-256";
pub const DELIVERY_HEADER: &str = "X-Halterio-Delivery";
pub const GITHUB_DELIVERY_HEADER: &str = "X-GitHub-Delivery";
pub const GITHUB_EVENT_HEADER: &str = "X-GitHub-Event";
/// The only headers a run sees. Never `Authorization`, a cookie or a
/// signature.
pub const PASSED_HEADERS: [&str; 5] = [
    "Content-Type",
    "User-Agent",
    GITHUB_EVENT_HEADER,
    GITHUB_DELIVERY_HEADER,
    DELIVERY_HEADER,
];
/// The trigger in plain words.
pub const WEBHOOK_DESCRIPTION: &str = "When its webhook is called";
/// A key the person brings (a GitHub webhook's secret) is this long.
pub const KEY_MIN_CHARS: usize = 16;
pub const KEY_MAX_CHARS: usize = 256;
/// Longest delivery id that names a call.
const MAX_DELIVERY_CHARS: usize = 128;
/// Longest header value a run sees.
const MAX_HEADER_CHARS: usize = 200;

/// "When its webhook is called". At most one per automation.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookTrigger {
    /// `whk_` and 32 hex digits, unique on its computer. The engine sets
    /// it when the automation is saved; a value from a client is ignored.
    #[serde(default)]
    pub hook_id: String,
    /// A signing key is stored: unsigned calls are refused. Views only:
    /// the engine sets it from its own store.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub signed: bool,
}

pub fn valid_hook_id(id: &str) -> bool {
    id.strip_prefix(HOOK_PREFIX).is_some_and(|hex| {
        hex.len() == 32
            && hex
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    })
}

pub fn new_hook_id() -> String {
    format!("{HOOK_PREFIX}{}", uuid::Uuid::new_v4().simple())
}

/// A new signing key: 64 hex digits (two v4 UUIDs' bytes, 244 random bits).
pub fn new_key() -> String {
    let mut key = String::with_capacity(64);
    for _ in 0..2 {
        for byte in uuid::Uuid::new_v4().into_bytes() {
            key.push_str(&format!("{byte:02x}"));
        }
    }
    key
}

/// Why `key` can't sign a webhook, if it can't.
pub fn check_key(key: &str) -> Result<(), &'static str> {
    let n = key.chars().count();
    if n < KEY_MIN_CHARS {
        return Err("A signing key has at least 16 characters");
    }
    if n > KEY_MAX_CHARS {
        return Err("A signing key has at most 256 characters");
    }
    if key.chars().any(char::is_control) || key.trim() != key {
        return Err("A signing key is one line, without spaces at either end");
    }
    Ok(())
}

/// A header's value, by name in any case.
pub fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(n, _)| n.trim().eq_ignore_ascii_case(name))
        .map(|(_, v)| v.trim())
}

/// The sender's id for this call (`X-GitHub-Delivery`, else
/// `X-Halterio-Delivery`), when it is a plain short name.
pub fn delivery_id(headers: &[(String, String)]) -> Option<String> {
    [GITHUB_DELIVERY_HEADER, DELIVERY_HEADER]
        .into_iter()
        .filter_map(|name| header(headers, name))
        .find(|id| {
            !id.is_empty()
                && id.chars().count() <= MAX_DELIVERY_CHARS
                && id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        })
        .map(str::to_string)
}

/// The GitHub event this call reports (`issue_comment`), when it says so.
pub fn github_event(headers: &[(String, String)]) -> Option<String> {
    header(headers, GITHUB_EVENT_HEADER)
        .filter(|e| {
            !e.is_empty()
                && e.len() <= 64
                && e.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
        .map(str::to_string)
}

/// The headers a run may see ([`PASSED_HEADERS`]), one line each, clipped.
pub fn passed_headers(headers: &[(String, String)]) -> Vec<(String, String)> {
    PASSED_HEADERS
        .iter()
        .filter_map(|name| {
            let value: String = header(headers, name)?
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .take(MAX_HEADER_CHARS)
                .collect();
            (!value.trim().is_empty()).then(|| (name.to_string(), value.trim().to_string()))
        })
        .collect()
}

/// "Own actions don't trigger" (H15): a GitHub event the signed-in `gh`
/// user (`me`) caused. Our agents act as the person through `gh`, so this
/// keeps a crew from waking its own lead. What GitHub reports itself
/// (checks, statuses, a merge) and a pull request the person opened still
/// count.
pub fn own_action(headers: &[(String, String)], body: &serde_json::Value, me: &str) -> bool {
    let Some(event) = header(headers, GITHUB_EVENT_HEADER) else {
        return false;
    };
    let me = me.trim();
    let sender = body["sender"]["login"].as_str().unwrap_or_default().trim();
    if me.is_empty() || !sender.eq_ignore_ascii_case(me) {
        return false;
    }
    let action = body["action"].as_str().unwrap_or_default();
    match event {
        "check_run" | "check_suite" | "status" | "workflow_run" | "deployment_status" => false,
        "pull_request" => {
            let merged = action == "closed" && body["pull_request"]["merged"] == true;
            !(merged || action == "opened")
        }
        _ => true,
    }
}

/// The command that calls `hook_id` on this computer.
pub fn call_command(hook_id: &str) -> String {
    format!("halterio automations deliver {hook_id} --body-file payload.json")
}

/// One line of "Calls received". Never the body or a header's value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookCall {
    pub at: DateTime<Utc>,
    /// The body's size.
    pub bytes: u64,
    /// `X-GitHub-Event`, when the call had one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<String>,
    pub verdict: WebhookVerdict,
    /// The run it started (or skipped).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
}

/// What became of a call. A newer engine's verdict an older client doesn't
/// know reads as [`WebhookVerdict::Other`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum WebhookVerdict {
    Ran,
    /// A run was recorded as skipped (the hourly limit, quiet hours…).
    Skipped {
        reason: String,
    },
    /// The same delivery (or, signed, the same body) came before.
    Duplicate,
    BadSignature,
    TooLarge,
    /// "Own actions don't trigger".
    OwnAction,
    /// The automation is off or paused after failures.
    Off,
    #[serde(other)]
    Other,
}

impl WebhookVerdict {
    /// In plain words, for the calls list and the CLI.
    pub fn describe(&self) -> String {
        match self {
            WebhookVerdict::Ran => "Ran".into(),
            WebhookVerdict::Skipped { reason } => format!("Skipped: {reason}"),
            WebhookVerdict::Duplicate => "Already received".into(),
            WebhookVerdict::BadSignature => "Refused: the signature doesn’t match".into(),
            WebhookVerdict::TooLarge => "Refused: over 256 KB".into(),
            WebhookVerdict::OwnAction => "Ignored: your own action".into(),
            WebhookVerdict::Off => "Ignored: the automation is off".into(),
            WebhookVerdict::Other => "Received".into(),
        }
    }

    /// Whether the call started (or queued) a run.
    pub fn ran(&self) -> bool {
        matches!(self, WebhookVerdict::Ran)
    }
}

/// The webhook trigger of `triggers`, if it has one.
pub fn webhook_of(triggers: &[super::Trigger]) -> Option<&WebhookTrigger> {
    triggers.iter().find_map(|t| match t {
        super::Trigger::Webhook(w) => Some(w),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::*;

    fn h(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(n, v)| (n.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn a_webhook_trigger_round_trips_and_says_what_it_is() {
        let trigger: Trigger =
            serde_json::from_value(serde_json::json!({ "kind": "webhook", "hookId": "whk_1" }))
                .unwrap();
        assert_eq!(
            trigger,
            Trigger::Webhook(WebhookTrigger {
                hook_id: "whk_1".into(),
                signed: false
            })
        );
        assert_eq!(trigger.kind(), TriggerKind::Webhook);
        assert_eq!(describe_trigger(&trigger), "When its webhook is called");
        // On the wire: a Run now trigger with the webhook beside it, and
        // `signed` only when it is.
        let json = serde_json::to_value(&trigger).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "kind": "manual", "webhook": { "hookId": "whk_1" } })
        );
        assert_eq!(serde_json::from_value::<Trigger>(json).unwrap(), trigger);
        let signed = Trigger::Webhook(WebhookTrigger {
            hook_id: "whk_1".into(),
            signed: true,
        });
        let json = serde_json::to_value(&signed).unwrap();
        assert_eq!(json["webhook"]["signed"], true);
        assert_eq!(serde_json::from_value::<Trigger>(json).unwrap(), signed);
        // An agent may write just the kind.
        assert_eq!(
            serde_json::from_value::<Trigger>(serde_json::json!({ "kind": "webhook" })).unwrap(),
            Trigger::Webhook(WebhookTrigger::default())
        );
        // A plain Run now stays one.
        assert_eq!(
            serde_json::to_value(Trigger::Manual).unwrap(),
            serde_json::json!({ "kind": "manual" })
        );
        assert_eq!(
            serde_json::from_value::<Trigger>(serde_json::json!({ "kind": "manual" })).unwrap(),
            Trigger::Manual
        );
    }

    #[test]
    fn the_approval_diff_names_the_webhook_and_never_a_key() {
        let a = template("nightly-audit", "p", crate::HarnessId::Codex, "UTC").unwrap();
        let mut b = a.clone();
        b.triggers.push(Trigger::Webhook(WebhookTrigger {
            hook_id: "whk_0123".into(),
            signed: true,
        }));
        let lines = diff(Some(&a), &b);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].field, "triggers");
        let after = lines[0].after.as_deref().unwrap();
        assert!(after.contains("When its webhook is called"), "{after}");
        assert!(!after.contains("whk_"), "{after}");
    }

    #[test]
    fn a_webhook_run_reads_as_run_now_on_the_wire() {
        let run = RunTrigger {
            kind: TriggerKind::Webhook,
            event_id: Some("webhook:d1".into()),
            scheduled_for: None,
            fired_at: Utc::now(),
            catch_up: false,
            label: "Webhook call".into(),
        };
        let json = serde_json::to_value(&run).unwrap();
        assert_eq!(json["kind"], "manual");
        assert_eq!(json["webhook"], true);
        assert_eq!(serde_json::from_value::<RunTrigger>(json).unwrap(), run);
        let manual = RunTrigger {
            kind: TriggerKind::Manual,
            ..run
        };
        let json = serde_json::to_value(&manual).unwrap();
        assert!(json.get("webhook").is_none());
        assert_eq!(serde_json::from_value::<RunTrigger>(json).unwrap(), manual);
    }

    /// The risk the brief names: a build from before webhooks (v0.8.0)
    /// reads a newer engine's snapshot. Its types, frozen here as they were,
    /// must parse every trigger and every run, or its whole page goes blank
    /// (it drops a snapshot it can't read).
    #[test]
    fn an_older_build_still_reads_a_snapshot_with_a_webhook() {
        mod old {
            use serde::Deserialize;
            #[derive(Debug, Deserialize, PartialEq)]
            #[serde(tag = "kind", rename_all = "snake_case")]
            pub enum Trigger {
                Schedule(serde_json::Value),
                Git(serde_json::Value),
                Pr(serde_json::Value),
                Linear(serde_json::Value),
                Folder(serde_json::Value),
                Automation(serde_json::Value),
                Manual,
            }
            #[derive(Debug, Deserialize, PartialEq)]
            #[serde(rename_all = "snake_case")]
            pub enum TriggerKind {
                Schedule,
                Git,
                Pr,
                Linear,
                Folder,
                Automation,
                Manual,
            }
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            pub struct RunTrigger {
                pub kind: TriggerKind,
                pub label: String,
            }
            #[derive(Deserialize)]
            pub struct Run {
                pub trigger: RunTrigger,
            }
            #[derive(Deserialize)]
            pub struct Automation {
                #[serde(default)]
                pub triggers: Vec<Trigger>,
            }
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            pub struct View {
                pub automation: Automation,
                #[serde(default)]
                pub last_run: Option<Run>,
            }
            #[derive(Deserialize)]
            pub struct Pending {
                pub proposed: Automation,
            }
            #[derive(Deserialize)]
            pub struct Snapshot {
                pub automations: Vec<View>,
                #[serde(default)]
                pub pending: Vec<Pending>,
                #[serde(default)]
                pub inbox: Vec<Run>,
            }
        }
        let mut a = template("nightly-audit", "p", crate::HarnessId::Codex, "UTC").unwrap();
        a.triggers.push(Trigger::Webhook(WebhookTrigger {
            hook_id: new_hook_id(),
            signed: true,
        }));
        a.triggers.push(Trigger::Manual);
        let run = AutomationRun {
            id: "run_1".into(),
            automation_id: "aut_1".into(),
            trigger: RunTrigger {
                kind: TriggerKind::Webhook,
                event_id: Some("webhook:d1".into()),
                scheduled_for: None,
                fired_at: Utc::now(),
                catch_up: false,
                label: "Webhook call: issue_comment".into(),
            },
            status: RunStatus::Settled,
            skip_reason: None,
            outcome: Some(Outcome::Done),
            summary: None,
            error: None,
            chat_id: None,
            branch: None,
            diff_stat: None,
            notes: Vec::new(),
            read: false,
            archived: false,
            created_at: Utc::now(),
            started_at: None,
            finished_at: None,
        };
        let snapshot = AutomationsSnapshot {
            automations: vec![AutomationView {
                automation: a.clone(),
                next_run_at: None,
                last_run: Some(run.clone()),
                activity: Vec::new(),
                error: None,
                consecutive_failures: 0,
                running: 0,
                queued: 0,
                project_name: None,
                stopped: None,
                webhook_calls: vec![WebhookCall {
                    at: Utc::now(),
                    bytes: 12,
                    event: Some("issue_comment".into()),
                    verdict: WebhookVerdict::Ran,
                    run_id: Some("run_1".into()),
                }],
                unheld: None,
            }],
            pending: vec![PendingChange {
                id: "chg_1".into(),
                automation_id: None,
                proposed: a,
                requested_by_chat: None,
                note: None,
                created_at: Utc::now(),
                unheld: None,
            }],
            inbox: vec![run],
            webhooks: true,
            ..Default::default()
        };
        let json = serde_json::to_value(&snapshot).unwrap();
        let old: old::Snapshot =
            serde_json::from_value(json.clone()).expect("an older build reads it");
        let triggers = &old.automations[0].automation.triggers;
        // The webhook reads as one more Run now.
        assert_eq!(triggers.last(), Some(&old::Trigger::Manual));
        assert_eq!(triggers[triggers.len() - 2], old::Trigger::Manual);
        assert_eq!(old.pending[0].proposed.triggers.len(), triggers.len());
        let last = old.automations[0].last_run.as_ref().unwrap();
        assert_eq!(last.trigger.kind, old::TriggerKind::Manual);
        assert_eq!(last.trigger.label, "Webhook call: issue_comment");
        assert_eq!(old.inbox[0].trigger.kind, old::TriggerKind::Manual);
        // And this build reads its own snapshot back whole.
        assert_eq!(
            serde_json::from_value::<AutomationsSnapshot>(json).unwrap(),
            snapshot
        );
    }

    #[test]
    fn a_verdict_this_build_doesn_t_know_still_reads() {
        let call: WebhookCall = serde_json::from_value(serde_json::json!({
            "at": "2026-11-24T10:00:00Z", "bytes": 3, "verdict": { "code": "from_the_future" }
        }))
        .unwrap();
        assert_eq!(call.verdict, WebhookVerdict::Other);
        let skipped = WebhookVerdict::Skipped {
            reason: "hit the hourly run limit".into(),
        };
        let json = serde_json::to_value(&skipped).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "code": "skipped", "reason": "hit the hourly run limit" })
        );
        assert_eq!(
            serde_json::from_value::<WebhookVerdict>(json).unwrap(),
            skipped
        );
        assert_eq!(
            serde_json::to_value(WebhookVerdict::BadSignature).unwrap(),
            serde_json::json!({ "code": "bad_signature" })
        );
    }

    #[test]
    fn verdicts_in_plain_words() {
        let cases = [
            (WebhookVerdict::Ran, "Ran"),
            (
                WebhookVerdict::Skipped {
                    reason: "hit the hourly run limit".into(),
                },
                "Skipped: hit the hourly run limit",
            ),
            (WebhookVerdict::Duplicate, "Already received"),
            (
                WebhookVerdict::BadSignature,
                "Refused: the signature doesn’t match",
            ),
            (WebhookVerdict::TooLarge, "Refused: over 256 KB"),
            (WebhookVerdict::OwnAction, "Ignored: your own action"),
            (WebhookVerdict::Off, "Ignored: the automation is off"),
        ];
        for (verdict, words) in cases {
            assert_eq!(verdict.describe(), words);
        }
    }

    #[test]
    fn own_actions_don_t_trigger_but_what_github_reports_does() {
        let body = |event: serde_json::Value| event;
        let me = serde_json::json!({ "sender": { "login": "Ada" }, "action": "created" });
        assert!(own_action(
            &h(&[("x-github-event", "issue_comment")]),
            &me,
            "ada"
        ));
        assert!(!own_action(
            &h(&[("X-GitHub-Event", "issue_comment")]),
            &me,
            "grace"
        ));
        assert!(!own_action(&h(&[]), &me, "ada"), "not from GitHub");
        assert!(!own_action(
            &h(&[("X-GitHub-Event", "issue_comment")]),
            &me,
            ""
        ));
        let suite =
            body(serde_json::json!({ "sender": { "login": "ada" }, "action": "completed" }));
        assert!(!own_action(
            &h(&[("X-GitHub-Event", "check_suite")]),
            &suite,
            "ada"
        ));
        let merged = serde_json::json!({
            "sender": { "login": "ada" }, "action": "closed", "pull_request": { "merged": true }
        });
        assert!(!own_action(
            &h(&[("X-GitHub-Event", "pull_request")]),
            &merged,
            "ada"
        ));
        let closed = serde_json::json!({
            "sender": { "login": "ada" }, "action": "closed", "pull_request": { "merged": false }
        });
        assert!(own_action(
            &h(&[("X-GitHub-Event", "pull_request")]),
            &closed,
            "ada"
        ));
        let opened = serde_json::json!({ "sender": { "login": "ada" }, "action": "opened" });
        assert!(!own_action(
            &h(&[("X-GitHub-Event", "pull_request")]),
            &opened,
            "ada"
        ));
    }

    #[test]
    fn only_plain_delivery_ids_and_listed_headers_pass() {
        assert_eq!(
            delivery_id(&h(&[(
                "x-github-delivery",
                "72d3162e-cc78-11e3-81ab-4c9367dc0958"
            )])),
            Some("72d3162e-cc78-11e3-81ab-4c9367dc0958".into())
        );
        assert_eq!(
            delivery_id(&h(&[("X-Halterio-Delivery", "d1")])),
            Some("d1".into())
        );
        assert_eq!(delivery_id(&h(&[("X-Halterio-Delivery", "a b")])), None);
        assert_eq!(
            delivery_id(&h(&[("X-Halterio-Delivery", &"x".repeat(129))])),
            None
        );
        let passed = passed_headers(&h(&[
            ("Authorization", "Bearer s3cret"),
            ("Cookie", "a=b"),
            ("X-Hub-Signature-256", "sha256=00"),
            ("content-type", "application/json"),
            ("X-GitHub-Event", "push"),
        ]));
        assert_eq!(
            passed,
            vec![
                ("Content-Type".to_string(), "application/json".to_string()),
                ("X-GitHub-Event".to_string(), "push".to_string()),
            ]
        );
        assert_eq!(
            github_event(&h(&[("X-GitHub-Event", "push; rm -rf")])),
            None
        );
    }

    #[test]
    fn hook_ids_and_keys() {
        let id = new_hook_id();
        assert!(valid_hook_id(&id), "{id}");
        assert!(!valid_hook_id("whk_1"));
        assert!(!valid_hook_id(&id.to_uppercase()));
        let key = new_key();
        assert_eq!(key.len(), 64);
        assert!(key.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(key, new_key());
        assert!(check_key(&key).is_ok());
        assert!(check_key("short").is_err());
        assert!(
            check_key(" sixteen chars ok").is_err(),
            "a space at the start"
        );
        assert!(check_key("sixteen\nchars ok").is_err(), "two lines");
        // GitHub's documented example key.
        assert!(check_key("It's a Secret to Everybody").is_ok());
        assert_eq!(
            call_command("whk_1"),
            "halterio automations deliver whk_1 --body-file payload.json"
        );
    }
}
