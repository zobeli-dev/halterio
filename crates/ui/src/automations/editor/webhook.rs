//! The webhook trigger's row in the editor (H15): "When its webhook is
//! called", how to call it on the automation's computer, its signing key (made here,
//! shown once, handed to the engine, never read back) and Delete hook.
//!
//! The key goes to the automation's computer in `SetAutomationWebhookKey`,
//! which this app's engine forwards over Direct Link only: a computer
//! reached only through Halterio's relay refuses it, and the page says to
//! rotate the key on that computer.

use gpui::{AnyElement, ClipboardItem, Context, SharedString, div, prelude::*, px};
use halterio_proto::automations::{Automation, Trigger, call_command, new_key, webhook_of};
use halterio_rpc::methods;

use super::{AutomationsPage, RowKind, block_row, meta, quiet_text, remove_button};
use crate::icons;
use crate::settings::widgets;
use crate::theme::Theme;

/// After a save: the engine didn't keep the webhook (it predates them).
pub(in crate::automations) const TOO_OLD: &str =
    "This computer’s Halterio is too old for webhooks. Update it, then add the webhook again.";
/// The key couldn't travel: that computer is reached through the relay.
pub(in crate::automations) const OVER_RELAY: &str =
    "Rotate the key on that computer or over a direct connection.";
pub(in crate::automations) const KEY_ONCE: &str = "Copy this key now. It won’t be shown again.";
/// Said beside "Require a signature": the replay rule (a signed body is deduped on its
/// hash, since the signature covers only the body).
pub(in crate::automations) const SIGNED_ONCE: &str =
    "A signed body is taken once: put a time or an id in it.";

/// Where the command runs: "this computer", or the Cloud computer the page
/// shows (the hook and its key live there).
pub(in crate::automations) fn call_line(place: &str) -> String {
    if place == THIS_COMPUTER {
        "Call it from this computer:".into()
    } else {
        format!("Call it on {place}:")
    }
}

pub(in crate::automations) fn unsigned_line(place: &str) -> String {
    format!("Anyone who can reach {place}’s Halterio can call it.")
}

pub(in crate::automations) fn signed_line(place: &str) -> String {
    format!("Signed with a key only {place} knows. {SIGNED_ONCE}")
}

const THIS_COMPUTER: &str = "this computer";

/// The computer a page showing `target` names: its own label from the
/// device select, "your Cloud computer" when there is one.
fn place_of(target: Option<&str>, choices: Vec<(Option<String>, String)>) -> String {
    let Some(target) = target else {
        return THIS_COMPUTER.into();
    };
    choices
        .into_iter()
        .find(|(id, _)| id.as_deref() == Some(target))
        .map(|(_, label)| label)
        .filter(|label| label != "Cloud computer")
        .unwrap_or_else(|| "your Cloud computer".into())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::automations) enum Confirm {
    Rotate,
    Delete,
}

/// The row's state on the page.
#[derive(Default)]
pub(in crate::automations) struct WebhookUi {
    pub(in crate::automations) confirm: Option<Confirm>,
    /// A key just made, for the automation it signs: shown until Done or
    /// another automation opens.
    pub(in crate::automations) shown: Option<(String, String)>,
    pub(in crate::automations) busy: bool,
    pub(in crate::automations) error: Option<String>,
}

/// Whether a save lost the webhook the draft had (an engine before H15
/// reads it as Run now).
pub(in crate::automations) fn dropped(sent: &Automation, saved: &Automation) -> bool {
    webhook_of(&sent.triggers).is_some() && webhook_of(&saved.triggers).is_none()
}

/// The key-setting call's failure in the person's words.
fn key_error(error: &str) -> String {
    if error.contains("end-to-end encrypted") {
        OVER_RELAY.into()
    } else {
        super::super::friendly("change the webhook’s key", error)
    }
}

impl AutomationsPage {
    /// The shown computer's engine takes webhook triggers.
    pub(super) fn webhooks_offered(&self) -> bool {
        self.snapshot.as_ref().is_some_and(|s| s.webhooks)
    }

    /// The saved automation's hook id, and whether a key is stored (from
    /// the engine's view, which a key change updates).
    fn webhook_state(&self, ix: usize) -> (Option<String>, Option<String>, bool) {
        let id = self.draft.as_ref().and_then(|d| d.id()).map(str::to_string);
        let row_hook = self
            .draft
            .as_ref()
            .and_then(|d| d.triggers.get(ix))
            .and_then(|r| match &r.original {
                Trigger::Webhook(w) => Some(w.hook_id.clone()),
                _ => None,
            })
            .filter(|h| !h.is_empty());
        let view = id.as_deref().and_then(|id| self.view_of(id));
        let from_view = view.and_then(|v| webhook_of(&v.automation.triggers));
        let hook = row_hook.or_else(|| from_view.map(|w| w.hook_id.clone()));
        let signed = from_view.is_some_and(|w| w.signed);
        (id.filter(|_| hook.is_some()), hook, signed)
    }

    pub(super) fn render_webhook_row(
        &mut self,
        theme: &Theme,
        ix: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (id, hook, signed) = self.webhook_state(ix);
        let place = place_of(self.target.as_deref(), self.device_choices(cx));
        let confirm = self.webhook.confirm;
        let busy = self.webhook.busy;
        let line = block_row(theme, ix == 0)
            .child(crate::automations::glyphs::glyph(
                icons::GLOBE,
                theme.text_muted,
                16.0,
            ))
            .child(div().child(halterio_proto::automations::WEBHOOK_DESCRIPTION))
            .child(div().flex_1())
            .child(remove_button(
                theme,
                format!("trigger-{ix}-remove"),
                cx.listener(|page, _, _, cx| {
                    page.webhook.confirm = Some(Confirm::Delete);
                    cx.notify();
                }),
            ));
        let mut extra = div()
            .mx(px(16.0))
            .pl(px(26.0))
            .pb(px(12.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .text_size(crate::typography::ui_rems(13.0));
        match (&id, &hook) {
            (Some(id), Some(hook)) => {
                let command = call_command(hook);
                let copy = command.clone();
                extra = extra
                    .child(quiet_text(theme, &call_line(&place)))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(code(theme, &command))
                            .child(
                                widgets::text_action(
                                    theme,
                                    widgets::ActionTone::Filled,
                                    "Copy command",
                                )
                                .id("webhook-copy-command")
                                .on_click(cx.listener(
                                    move |page, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            copy.clone(),
                                        ));
                                        page.notice = Some("Copied the command".into());
                                        cx.notify();
                                    },
                                )),
                            ),
                    );
                let flip_id = id.clone();
                extra = extra.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            div()
                                .id("webhook-signed")
                                .cursor_pointer()
                                .on_click(cx.listener(move |page, _, _, cx| {
                                    if page.webhook.busy {
                                        return;
                                    }
                                    let key = (!signed).then(new_key);
                                    page.set_webhook_key(flip_id.clone(), key, cx);
                                }))
                                .child(widgets::toggle_switch(theme, signed, "webhook-signed")),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(widgets::row_title(theme, "Require a signature".to_string()))
                                .child(meta(
                                    theme,
                                    &if signed {
                                        signed_line(&place)
                                    } else {
                                        unsigned_line(&place)
                                    },
                                )),
                        )
                        .when(signed && confirm.is_none(), |el| {
                            el.child(
                                widgets::text_action(
                                    theme,
                                    widgets::ActionTone::Quiet,
                                    "Rotate key…",
                                )
                                .id("webhook-rotate")
                                .on_click(cx.listener(
                                    |page, _, _, cx| {
                                        page.webhook.confirm = Some(Confirm::Rotate);
                                        cx.notify();
                                    },
                                )),
                            )
                        }),
                );
            }
            _ => {
                extra = extra.child(meta(theme, "Save to get its address"));
            }
        }
        if let Some(which) = confirm {
            let (title, body, yes) = match which {
                Confirm::Rotate => (
                    "Rotate the signing key?",
                    "Calls signed with the old key will be refused.",
                    "Rotate",
                ),
                Confirm::Delete => (
                    "Delete this webhook?",
                    "Calls to it will stop working.",
                    "Delete",
                ),
            };
            let target = id.clone();
            let row_ix = ix;
            extra = extra.child(
                div()
                    .p(px(12.0))
                    .rounded(px(10.0))
                    .bg(theme.wash(0.05))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(widgets::row_title(theme, title.to_string()))
                    .child(meta(theme, body))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(6.0))
                            .child(
                                widgets::text_action(
                                    theme,
                                    if which == Confirm::Delete {
                                        widgets::ActionTone::Danger
                                    } else {
                                        widgets::ActionTone::Solid
                                    },
                                    yes,
                                )
                                .id("webhook-confirm")
                                .on_click(cx.listener(
                                    move |page, _, _, cx| {
                                        page.webhook.confirm = None;
                                        match which {
                                            // Off the draft; the save drops the
                                            // key and the calls with it.
                                            Confirm::Delete => {
                                                page.edit(
                                                    |d| {
                                                        if d.triggers.get(row_ix).is_some_and(|r| {
                                                            r.kind == RowKind::Webhook
                                                        }) {
                                                            d.triggers.remove(row_ix);
                                                        }
                                                    },
                                                    cx,
                                                );
                                                if row_ix < page.selects.rows.len() {
                                                    page.selects.rows.remove(row_ix);
                                                }
                                            }
                                            Confirm::Rotate => {
                                                if let Some(id) = target.clone() {
                                                    page.set_webhook_key(id, Some(new_key()), cx);
                                                }
                                            }
                                        }
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                widgets::text_action(theme, widgets::ActionTone::Quiet, "Cancel")
                                    .id("webhook-cancel")
                                    .on_click(cx.listener(|page, _, _, cx| {
                                        page.webhook.confirm = None;
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        }
        let shown = self
            .webhook
            .shown
            .clone()
            .filter(|(for_id, _)| id.as_deref() == Some(for_id.as_str()));
        if let Some((_, key)) = shown {
            let copy = key.clone();
            extra = extra.child(
                div()
                    .p(px(12.0))
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(theme.warning.opacity(0.5))
                    .bg(theme.warning.opacity(0.08))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(widgets::row_title(theme, KEY_ONCE.to_string()))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(code(theme, &key))
                            .child(
                                widgets::text_action(theme, widgets::ActionTone::Filled, "Copy key")
                                    .id("webhook-copy-key")
                                    .on_click(cx.listener(move |page, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                                        page.notice = Some("Copied the key".into());
                                        cx.notify();
                                    })),
                            )
                            .child(
                                widgets::text_action(theme, widgets::ActionTone::Quiet, "Done")
                                    .id("webhook-key-done")
                                    .on_click(cx.listener(|page, _, _, cx| {
                                        page.webhook.shown = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(meta(
                        theme,
                        "Sign each call: X-Halterio-Signature-256 (or GitHub’s X-Hub-Signature-256) \
                         set to sha256= and the HMAC-SHA256 of the body.",
                    )),
            );
        }
        if busy {
            extra = extra.child(meta(theme, "Saving the key…"));
        }
        if let Some(error) = self.webhook.error.clone() {
            extra = extra.child(
                div()
                    .text_size(crate::typography::ui_rems(12.0))
                    .text_color(theme.danger)
                    .child(error),
            );
        }
        div()
            .flex()
            .flex_col()
            .child(line)
            .child(extra)
            .into_any_element()
    }

    /// Hand `key` (made here) to the automation's computer, or remove it.
    /// The key is shown only once the engine has it.
    fn set_webhook_key(&mut self, id: String, key: Option<String>, cx: &mut Context<Self>) {
        self.webhook.error = None;
        if self.fixture {
            // Fixtures: no engine; show what a success shows.
            self.webhook.shown = key.map(|k| (id, k));
            cx.notify();
            return;
        }
        let Some(engine) = self.engine(cx) else {
            self.webhook.error =
                Some(crate::user_error::engine_unavailable(self.state.read(cx)).into());
            cx.notify();
            return;
        };
        let params = match &key {
            Some(key) => serde_json::json!({ "id": id, "action": "set", "key": key }),
            None => serde_json::json!({ "id": id, "action": "remove" }),
        };
        let params = self.params(params);
        self.webhook.busy = true;
        self.webhook.shown = None;
        let task = cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::SET_AUTOMATION_WEBHOOK_KEY, params)
                .await;
            let _ = this.update(cx, |page, cx| {
                page.webhook.busy = false;
                match result {
                    Ok(_) => page.webhook.shown = key.map(|k| (id, k)),
                    Err(err) => page.webhook.error = Some(key_error(&err.to_string())),
                }
                cx.notify();
            });
        });
        task.detach();
        cx.notify();
    }

    /// A bug's "From outside…" (H15): a new automation that messages the
    /// bug when its webhook is called (the outside prompt, six an hour), on
    /// the bug's computer; nothing is saved until the person saves.
    pub(crate) fn open_new_outside(
        &mut self,
        target: Option<String>,
        chat_id: String,
        project: String,
        harness: halterio_proto::HarnessId,
        cx: &mut Context<Self>,
    ) {
        if self.keeps_draft(&target, None, cx) {
            return; // an automation with unsaved changes stays, with a notice
        }
        self.open_new_message(target, chat_id, project, harness, cx);
        let Some(d) = self.draft.as_mut() else {
            return;
        };
        d.triggers.clear();
        self.selects.rows.clear();
        self.add_trigger("webhook", cx);
        if let Some(d) = self.draft.as_mut() {
            d.title
                .update(cx, |i, cx| i.set_text("From outside".to_string(), cx));
        }
    }

    /// Fixtures: the one-time key box, as after Rotate.
    pub(in crate::automations) fn fixture_show_webhook_key(&mut self, key: &str) {
        if let Some(id) = self.draft.as_ref().and_then(|d| d.id()) {
            self.webhook.shown = Some((id.to_string(), key.to_string()));
        }
    }
}

/// A command or a key: monospaced, selectable-looking, on a wash.
fn code(theme: &Theme, text: &str) -> gpui::Div {
    div()
        .min_w_0()
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .bg(theme.wash(0.06))
        .font_family(theme.font_mono.clone())
        .text_size(crate::typography::ui_rems(12.0))
        .text_color(theme.text)
        .child(SharedString::from(text.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::automations::WebhookTrigger;

    /// The row names the computer the hook lives on, not the one the
    /// person sits at, and says a signed body is taken once.
    #[test]
    fn the_row_names_the_computer_the_hook_lives_on() {
        let one = vec![
            (None, "This Mac".to_string()),
            (Some("d1".to_string()), "Cloud computer".to_string()),
        ];
        assert_eq!(place_of(None, one.clone()), "this computer");
        assert_eq!(place_of(Some("d1"), one.clone()), "your Cloud computer");
        assert_eq!(place_of(Some("gone"), one), "your Cloud computer");
        let two = vec![
            (None, "This Mac".to_string()),
            (Some("d1".to_string()), "Cloud computer".to_string()),
            (Some("d2".to_string()), "Build box".to_string()),
        ];
        assert_eq!(place_of(Some("d2"), two), "Build box");
        assert_eq!(call_line("this computer"), "Call it from this computer:");
        assert_eq!(call_line("your Cloud computer"), "Call it on your Cloud computer:");
        assert_eq!(
            unsigned_line("Build box"),
            "Anyone who can reach Build box’s Halterio can call it."
        );
        assert!(signed_line("this computer").starts_with("Signed with a key only this computer knows. "));
        assert!(signed_line("this computer").ends_with(SIGNED_ONCE));
    }

    #[test]
    fn a_save_that_lost_the_webhook_is_noticed() {
        let mut sent =
            super::super::Draft::blank("space-1".into(), halterio_proto::HarnessId::Codex);
        sent.triggers = vec![Trigger::Webhook(WebhookTrigger::default())];
        let mut saved = sent.clone();
        assert!(!dropped(&sent, &saved));
        saved.triggers = vec![Trigger::Manual];
        assert!(dropped(&sent, &saved));
        assert_eq!(
            key_error("Secrets travel only over an end-to-end encrypted connection."),
            OVER_RELAY
        );
    }

    fn page(cx: &mut gpui::TestAppContext) -> gpui::Entity<AutomationsPage> {
        use gpui::AppContext as _;
        let state = cx.new(|_| {
            let mut s = crate::state::AppState::new();
            s.local_device_id = Some("local".into());
            s.spaces = vec![
                serde_json::from_value(serde_json::json!({
                    "id": "web", "deviceId": "local", "path": "/p/web",
                    "createdAt": "2026-11-01T00:00:00Z",
                }))
                .unwrap(),
            ];
            s
        });
        cx.new(|cx| {
            AutomationsPage::fixture(
                state,
                halterio_proto::automations::AutomationsSnapshot::default(),
                Vec::new(),
                cx,
            )
        })
    }

    /// "Webhook called" on a message to a bug: the outside prompt, six an
    /// hour, one webhook only; the menu offers it only where the engine
    /// takes it.
    #[gpui::test]
    fn a_webhook_for_a_bug_starts_with_the_outside_prompt(cx: &mut gpui::TestAppContext) {
        let page = page(cx);
        page.update(cx, |page, cx| {
            assert!(!page.webhooks_offered(), "an engine before H15");
            page.snapshot.as_mut().unwrap().webhooks = true;
            assert!(page.webhooks_offered());
            page.open_new_message(
                None,
                "bug".into(),
                "web".into(),
                halterio_proto::HarnessId::ClaudeCode,
                cx,
            );
            page.add_trigger("webhook", cx);
            let draft = page.draft.as_ref().unwrap();
            let a = draft.to_automation(cx).unwrap();
            assert_eq!(
                a.action.prompt,
                halterio_proto::hive_outside::OUTSIDE_PROMPT
            );
            assert_eq!(a.policy.max_runs_per_hour, 6);
            assert!(webhook_of(&a.triggers).is_some());
            assert_eq!(
                halterio_proto::automations::describe_trigger(
                    a.triggers
                        .iter()
                        .find(|t| matches!(t, Trigger::Webhook(_)))
                        .unwrap()
                ),
                "When its webhook is called"
            );
            page.add_trigger("webhook", cx);
            let draft = page.draft.as_ref().unwrap();
            assert_eq!(
                draft.error.as_deref(),
                Some("An automation has at most one webhook")
            );
            let webhooks = draft
                .to_automation(cx)
                .unwrap()
                .triggers
                .iter()
                .filter(|t| matches!(t, Trigger::Webhook(_)))
                .count();
            assert_eq!(webhooks, 1);
        });
    }

    /// The Overview's "From outside…": the webhook alone, no timer.
    #[gpui::test]
    fn from_outside_opens_a_webhook_for_the_bug(cx: &mut gpui::TestAppContext) {
        let page = page(cx);
        page.update(cx, |page, cx| {
            page.open_new_outside(
                None,
                "bug".into(),
                "web".into(),
                halterio_proto::HarnessId::ClaudeCode,
                cx,
            );
            let a = page.draft.as_ref().unwrap().to_automation(cx).unwrap();
            assert_eq!(a.name, "From outside");
            assert_eq!(a.action.chat.as_deref(), Some("bug"));
            assert!(
                matches!(
                    a.triggers.as_slice(),
                    [Trigger::Webhook(_), Trigger::Manual]
                ),
                "{:?}",
                a.triggers
            );
            assert_eq!(
                a.action.prompt,
                halterio_proto::hive_outside::OUTSIDE_PROMPT
            );
            assert_eq!(a.policy.max_runs_per_hour, 6);
        });
    }
}
