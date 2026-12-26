//! The webhook trigger (H15; HB2 of docs/design/halterio-bot.md, "local
//! receive"): `halterio automations deliver` on this computer hands an
//! outside call to the automation that owns the hook. No port is opened;
//! the call arrives over the engine's authenticated IPC
//! (`DeliverAutomationWebhook`, which no paired device and not the account
//! relay may send).
//!
//! - Like a schedule, a call respects the switch, quiet hours, preflight,
//!   the queue and the hourly limit (it is not a Run now).
//! - The signing key lives only in `automation-secrets.json`
//!   ([`halterio_proto::automations::WEBHOOK_SECRET_KEY`]); it reaches the
//!   engine in a `SetAutomationWebhookKey` request and never leaves it.
//!   A signed call is checked in constant time, and a signed body is taken
//!   once: a replayed body, whatever its delivery id, is "Already received".
//! - The body is information: pretty-printed into the run's
//!   `<automation-event>` block with a few headers, never into the prompt
//!   (`{{webhook.event}}` is the only variable, the GitHub event's name).
//! - "Own actions don't trigger": a GitHub event the signed-in `gh` user
//!   caused is ignored (`own_action`), so a crew writing as the person
//!   doesn't wake its own lead.
//! - What became of each call (never its body) is kept in
//!   `automations/<id>/webhook-calls.json`, newest first.

use std::sync::LazyLock;
use std::time::Instant;

use halterio_proto::automations::{
    GITHUB_SIGNATURE_HEADER, MAX_VIEW_CALLS, MAX_WEBHOOK_BODY, MAX_WEBHOOK_CALLS, SIGNATURE_HEADER,
    WEBHOOK_SECRET_KEY, WebhookCall, WebhookTrigger, WebhookVerdict, check_key, delivery_id,
    github_event, header, new_hook_id, own_action, passed_headers, webhook_of,
};
use hmac::{Hmac, Mac as _};
use sha2::{Digest as _, Sha256};

use super::*;

const CALLS_FILE: &str = "webhook-calls.json";
/// What the account relay answers a `DeliverAutomationWebhook`.
pub(crate) const WEBHOOK_RELAY_REFUSAL: &str = "A webhook call is handed over on the computer its \
     automation runs on, not through Halterio’s relay.";
/// How long the signed-in `gh` user is remembered.
const LOGIN_TTL: Duration = Duration::from_secs(10 * 60);

/// One writer of a calls file at a time.
static CALLS: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));
/// The `gh` user, looked up only for a call that names a GitHub sender.
static LOGIN: LazyLock<Mutex<Option<(Instant, Option<String>)>>> =
    LazyLock::new(|| Mutex::new(None));

/// Whether `header` (`sha256=<hex>`) is the HMAC-SHA256 of `body` with
/// `secret`. The comparison takes the same time however much matches.
pub(crate) fn verify_signature(secret: &str, body: &[u8], header: Option<&str>) -> bool {
    let Some(hex) = header
        .map(str::trim)
        .and_then(|h| h.strip_prefix("sha256="))
    else {
        return false;
    };
    let Some(signature) = decode_hex(hex.trim()) else {
        return false;
    };
    if signature.len() != 32 {
        return false;
    }
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(body);
    mac.verify_slice(&signature).is_ok()
}

fn decode_hex(text: &str) -> Option<Vec<u8>> {
    if text.len() % 2 != 0 || !text.is_ascii() {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The `gh` user, remembered for a while (a lookup runs `gh api user`).
async fn github_login() -> Option<String> {
    if let Some((at, login)) = lock(&LOGIN).clone()
        && at.elapsed() < LOGIN_TTL
    {
        return login;
    }
    let login = triggers::gh_login().await;
    *lock(&LOGIN) = Some((Instant::now(), login.clone()));
    login
}

#[cfg(test)]
pub(super) fn set_login_for_tests(login: Option<&str>) {
    *lock(&LOGIN) = Some((Instant::now(), login.map(str::to_string)));
}

/// What a run is told about a call: a few headers, then the body
/// (pretty-printed when it is JSON).
fn event_data(
    body: &[u8],
    headers: &[(String, String)],
    json: Option<&serde_json::Value>,
) -> EventData {
    let mut event = EventData::default();
    let lines: Vec<String> = passed_headers(headers)
        .into_iter()
        .map(|(name, value)| format!("{name}: {value}"))
        .collect();
    event.push("Webhook headers", lines.join("\n"));
    let text = match json {
        Some(json) => serde_json::to_string_pretty(json)
            .unwrap_or_else(|_| String::from_utf8_lossy(body).into_owned()),
        None => String::from_utf8_lossy(body).into_owned(),
    };
    event.push("Webhook body", text);
    event
}

impl Automations {
    /// Hand an outside call to the automation that owns `key` (its hook id,
    /// or the automation's id). An error only when no automation has that
    /// webhook; every other outcome is a [`WebhookCall`], kept in its list.
    pub async fn deliver_webhook(
        &self,
        key: &str,
        body: Vec<u8>,
        headers: Vec<(String, String)>,
    ) -> Result<WebhookCall, EngineError> {
        let key = key.trim();
        let a = self
            .inner
            .store
            .read(|d| {
                d.automations
                    .iter()
                    .find(|a| {
                        webhook_of(&a.triggers)
                            .is_some_and(|w| w.hook_id == key || (!key.is_empty() && a.id == key))
                    })
                    .cloned()
            })
            .ok_or_else(|| other("No automation has that webhook"))?;
        let now = self.now();
        let event_name = github_event(&headers);
        let mut call = WebhookCall {
            at: now,
            bytes: body.len() as u64,
            event: event_name.clone(),
            verdict: WebhookVerdict::Other,
            run_id: None,
        };
        call.verdict = 'judged: {
            if body.len() > MAX_WEBHOOK_BODY {
                break 'judged WebhookVerdict::TooLarge;
            }
            let secret = self.inner.store.webhook_secret(&a.id);
            if let Some(secret) = &secret {
                let signature = header(&headers, SIGNATURE_HEADER)
                    .or_else(|| header(&headers, GITHUB_SIGNATURE_HEADER));
                if !verify_signature(secret, &body, signature) {
                    break 'judged WebhookVerdict::BadSignature;
                }
            }
            if !self.active().iter().any(|x| x.id == a.id) {
                break 'judged WebhookVerdict::Off;
            }
            let json = serde_json::from_slice::<serde_json::Value>(&body).ok();
            if let Some(json) = &json
                && event_name.is_some()
                && json["sender"]["login"].is_string()
                && let Some(me) = github_login().await
                && own_action(&headers, json, &me)
            {
                break 'judged WebhookVerdict::OwnAction;
            }
            // A signed body is taken once (the signature covers the body
            // only, so a replay could carry any delivery id); an unsigned
            // call is one per delivery id, else per body and minute.
            let event_id = if secret.is_some() {
                format!("webhook:sha256:{}", sha256_hex(&body))
            } else {
                match delivery_id(&headers) {
                    Some(id) => format!("webhook:{id}"),
                    None => format!(
                        "webhook:{}:{}",
                        &sha256_hex(&body)[..32],
                        now.format("%Y%m%d%H%M")
                    ),
                }
            };
            let mut vars = Vars::default();
            if let Some(name) = &event_name {
                vars.set("webhook.event", name);
            }
            let mut fire = Fire::manual("", now);
            fire.manual = false;
            fire.trigger = RunTrigger {
                kind: TriggerKind::Webhook,
                event_id: Some(event_id.clone()),
                scheduled_for: None,
                fired_at: now,
                catch_up: false,
                label: match &event_name {
                    Some(name) => format!("Webhook call: {name}"),
                    None => "Webhook call".into(),
                },
            };
            fire.vars = vars;
            fire.event = event_data(&body, &headers, json.as_ref());
            let runs = self.fire(&a, fire).await?;
            let Some(run) = runs.into_iter().next() else {
                break 'judged WebhookVerdict::Duplicate;
            };
            call.run_id = Some(run.id.clone());
            // A skip for a reason that passes (the bug paused, the hourly
            // limit, a full queue) gives the event back: unlike a timer, an
            // outside event doesn't come again by itself, so the sender's
            // redelivery must be taken, not "Already received".
            if matches!(run.status, RunStatus::Skipped)
                && matches!(
                    run.skip_reason,
                    Some(
                        SkipReason::Paused
                            | SkipReason::RateLimited
                            | SkipReason::QueueFull
                            | SkipReason::PreviousRunning
                    )
                )
                && let Err(err) = self.inner.store.release_event(&a.id, &event_id)
            {
                tracing::warn!(error = %err, "giving a skipped webhook call back failed");
            }
            match (run.status, &run.skip_reason) {
                (RunStatus::Skipped, reason) => WebhookVerdict::Skipped {
                    reason: reason
                        .as_ref()
                        .map(SkipReason::describe)
                        .unwrap_or_default(),
                },
                _ => WebhookVerdict::Ran,
            }
        };
        if call.verdict.ran() {
            self.dispatch().await;
        }
        self.record_call(&a.id, &call);
        self.publish();
        Ok(call)
    }

    /// Store `key` as the automation's signing key, or (`None`) remove it.
    /// The key comes from the person's app or CLI, which shows it once;
    /// the reply says only that it is set.
    pub fn set_webhook_key(&self, id: &str, key: Option<&str>) -> Result<Automation, EngineError> {
        let mut a = self
            .inner
            .store
            .automation(id)
            .ok_or_else(|| other("Automation not found"))?;
        if webhook_of(&a.triggers).is_none() {
            return Err(other(
                "This automation has no webhook. Add one and save first.",
            ));
        }
        if let Some(key) = key {
            check_key(key).map_err(other)?;
        }
        self.inner.store.set_webhook_secret(id, key)?;
        self.publish();
        self.mark_ready(&mut a);
        Ok(a)
    }

    /// On save: at most one webhook, its hook id picked here (the one it
    /// had, else a new one), never by a client or an agent.
    pub(super) fn prepare_webhook(
        &self,
        a: &mut Automation,
        existing: Option<&Automation>,
    ) -> Result<(), EngineError> {
        let count = a
            .triggers
            .iter()
            .filter(|t| matches!(t, Trigger::Webhook(_)))
            .count();
        if count > 1 {
            return Err(other("An automation has at most one webhook"));
        }
        let kept = existing
            .and_then(|e| webhook_of(&e.triggers))
            .map(|w| w.hook_id.clone())
            .filter(|id| !id.is_empty());
        for trigger in &mut a.triggers {
            if let Trigger::Webhook(w) = trigger {
                w.hook_id = kept.clone().unwrap_or_else(new_hook_id);
                w.signed = false;
            }
        }
        Ok(())
    }

    /// The signing key goes on with the webhook through a save (whose tool
    /// secrets replace the stored ones), and with it the list of calls; a
    /// save without one drops both.
    pub(super) fn keep_webhook_secret(
        &self,
        a: &Automation,
        secrets: &mut BTreeMap<String, BTreeMap<String, String>>,
    ) {
        if webhook_of(&a.triggers).is_some() {
            if let Some(stored) = self
                .inner
                .store
                .tool_secrets(&a.id)
                .remove(WEBHOOK_SECRET_KEY)
            {
                secrets.insert(WEBHOOK_SECRET_KEY.to_string(), stored);
            }
        } else if let Ok(dir) = self.inner.store.automation_dir(&a.id) {
            let _ = std::fs::remove_file(dir.join(CALLS_FILE));
        }
    }

    /// A client from before webhooks (v0.8.0) reads a webhook as Run now
    /// and saves it back as one, which would drop the hook, its key and its
    /// calls. Such a client can't show a webhook or take one out, so its
    /// save keeps the stored one (`SaveAutomation` without `knowsWebhooks`).
    pub fn keep_webhook_from_older_client(&self, a: &mut Automation) {
        if a.id.is_empty() || webhook_of(&a.triggers).is_some() {
            return;
        }
        let Some(existing) = self.inner.store.automation(&a.id) else {
            return;
        };
        let Some(at) = existing
            .triggers
            .iter()
            .position(|t| matches!(t, Trigger::Webhook(_)))
        else {
            return;
        };
        let webhook = existing.triggers[at].clone();
        a.triggers.insert(at.min(a.triggers.len()), webhook);
    }

    /// Views: `signed` says whether a key is stored.
    pub(super) fn mark_signed(&self, a: &mut Automation) {
        let signed = self.inner.store.webhook_secret(&a.id).is_some();
        for trigger in &mut a.triggers {
            if let Trigger::Webhook(w) = trigger {
                w.signed = signed;
            }
        }
    }

    /// An agent never picks a hook id or signs one: the person does, once
    /// the change is approved.
    pub(super) fn strip_proposed_webhook(proposed: &mut Automation) {
        for trigger in &mut proposed.triggers {
            if let Trigger::Webhook(w) = trigger {
                *w = WebhookTrigger::default();
            }
        }
    }

    /// The view's calls: the newest [`MAX_VIEW_CALLS`].
    pub(super) fn view_calls(&self, a: &Automation) -> Vec<WebhookCall> {
        if webhook_of(&a.triggers).is_none() {
            return Vec::new();
        }
        let mut calls = self.calls(&a.id);
        calls.truncate(MAX_VIEW_CALLS);
        calls
    }

    fn calls(&self, id: &str) -> Vec<WebhookCall> {
        self.inner
            .store
            .automation_dir(id)
            .ok()
            .and_then(|dir| std::fs::read(dir.join(CALLS_FILE)).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn record_call(&self, id: &str, call: &WebhookCall) {
        let _one = lock(&CALLS);
        let mut calls = self.calls(id);
        calls.insert(0, call.clone());
        calls.truncate(MAX_WEBHOOK_CALLS);
        let written = self.inner.store.automation_dir(id).and_then(|dir| {
            let bytes = serde_json::to_vec_pretty(&calls)
                .map_err(|e| other(format!("serialize webhook calls: {e}")))?;
            store::write_atomic(&dir.join(CALLS_FILE), &bytes)
        });
        if let Err(error) = written {
            tracing::warn!(automation = %id, %error, "couldn't keep a webhook call");
        }
    }
}

/// `prepare_webhook` refuses a tool named like the key's slot.
pub(super) fn check_tool_name(name: &str) -> Result<(), String> {
    if name == WEBHOOK_SECRET_KEY {
        return Err(format!("{name:?} can't name a tool"));
    }
    Ok(())
}

/// A pull request comment that names a bug (`@<name>`) doesn't wake it
/// when a crew wrote it: those end with the attribution marker, and they
/// are the person's login too.
pub(super) fn crew_wrote(prefix: &str, text: Option<&str>) -> bool {
    prefix.starts_with('@')
        && text.is_some_and(halterio_proto::hive_outside::has_attribution_marker)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GitHub's documented example ("Validating webhook deliveries").
    #[test]
    fn the_github_example_verifies_and_nothing_else_does() {
        let secret = "It's a Secret to Everybody";
        let body = b"Hello, World!";
        let good = "sha256=757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17";
        assert!(verify_signature(secret, body, Some(good)));
        assert!(verify_signature(secret, body, Some(&format!("  {good} "))));
        assert!(
            !verify_signature(secret, b"Hello, World?", Some(good)),
            "a flipped byte"
        );
        assert!(!verify_signature(
            "another key of some length",
            body,
            Some(good)
        ));
        assert!(!verify_signature(secret, body, None), "no header");
        assert!(
            !verify_signature(
                secret,
                body,
                Some("sha1=0123456789abcdef0123456789abcdef01234567")
            ),
            "sha1"
        );
        assert!(
            !verify_signature(secret, body, Some(&good[..good.len() - 2])),
            "short"
        );
        assert!(
            !verify_signature(secret, body, Some(&format!("{good}00"))),
            "long"
        );
        assert!(
            !verify_signature(secret, body, Some("sha256=zz")),
            "not hex"
        );
    }

    #[test]
    fn only_a_marked_comment_naming_a_bug_is_the_crews() {
        let marked = Some("Done. Opened by Scout’s crew in Halterio. <!-- halterio-hive -->");
        assert!(crew_wrote("@scout", marked));
        assert!(!crew_wrote("@scout", Some("@scout have a look")));
        assert!(
            !crew_wrote("/halterio", marked),
            "a command prefix keeps working"
        );
        assert!(check_tool_name(WEBHOOK_SECRET_KEY).is_err());
        assert!(check_tool_name("slack").is_ok());
    }
}
