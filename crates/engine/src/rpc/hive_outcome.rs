//! `HiveOutcome` and `ApproveHiveOutcome` (H20, docs/design/hive.md §10), on
//! the bug's host, and `AskHiveBug` (H22, §5), on the asker's; with what an
//! agent's call of them may do ([`EngineRpc::own_bug_only`], a step of
//! `agent_gate`).

use super::*;

use super::agent_gate::{HELD_OUTSIDE, UNKNOWN_SESSION};

/// What an agent gets for the steps only the person takes.
const THE_PERSON_S: &str = "Only the person can approve how an outcome is measured, set its goal, \
add turns or end it. Tell them what you suggest.";
const OWN_OUTCOME: &str = "A bug can only see and propose its own outcome.";
const NOT_A_BUG: &str = "This session isn’t a bug in the Hive, so it has no outcome.";
const HELD_OUTCOME: &str = "A Read only or Can edit session can’t propose what Halterio measures. \
Tell the person what you would measure.";

/// Whether [`EngineRpc::own_bug_only`] says who may call `method`.
pub(super) fn is_bug_tool(method: &str) -> bool {
    matches!(
        method,
        methods::HIVE_OUTCOME | methods::APPROVE_HIVE_OUTCOME | methods::ASK_HIVE_BUG
    )
}

impl EngineRpc {
    /// An agent's call of a bug's own tools, as `origin`: its own bug's
    /// outcome, whatever chat it names, and only to propose; and a question
    /// only in its own name.
    pub(super) fn own_bug_only(
        &self,
        method: &str,
        params: &mut serde_json::Value,
        origin: Option<&str>,
    ) -> Result<(), RpcError> {
        let refuse = |why: &str| Err(RpcError::Failed(why.into()));
        if method == methods::APPROVE_HIVE_OUTCOME {
            return refuse(THE_PERSON_S);
        }
        let Some(origin) = origin else {
            return refuse(UNKNOWN_SESSION);
        };
        let held = self.sessions.enforcement().level_of(origin).is_some();
        let named = params.get("chatId").and_then(serde_json::Value::as_str);
        let elsewhere = params
            .get("targetDeviceId")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|device| device != self.doc_host.device_id());
        let own = if method == methods::ASK_HIVE_BUG {
            if held {
                return refuse(HELD_OUTSIDE);
            }
            origin.to_owned()
        } else {
            let Some(lead) = crate::hive_threads::lead_of(&self.workspace, origin) else {
                return refuse(NOT_A_BUG);
            };
            if elsewhere || named.is_some_and(|chat| chat != origin && chat != lead.bug_id) {
                return refuse(OWN_OUTCOME);
            }
            match params.pointer("/action/kind").and_then(serde_json::Value::as_str) {
                Some("get") => {}
                // The command it proposes would run outside what holds it.
                Some("propose" | "suggestGoal") if held => return refuse(HELD_OUTCOME),
                Some("propose" | "suggestGoal") => {}
                _ => return refuse(THE_PERSON_S),
            }
            lead.bug_id
        };
        if let Some(map) = params.as_object_mut() {
            map.insert("chatId".into(), serde_json::json!(own));
        }
        Ok(())
    }

    /// Why an agent's `createChat` under `parent` is refused: its bug's turns
    /// for the week are spent.
    pub(super) fn crew_over_budget(&self, params: &serde_json::Value) -> Result<(), RpcError> {
        let refusal = params
            .get("parentChatId")
            .and_then(serde_json::Value::as_str)
            .zip(self.hive_outcomes.as_ref())
            .and_then(|(parent, outcomes)| outcomes.crew_refusal(parent));
        refusal.map_or(Ok(()), |why| Err(RpcError::Failed(why)))
    }

    pub(super) fn ask_hive_bug(&self, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        let wake = self
            .parent_wake
            .as_ref()
            .ok_or_else(|| RpcError::Failed("Asking other bugs isn’t running here.".into()))?;
        let asked = wake.ask(parse_params(params)?).map_err(RpcError::Failed)?;
        RpcReply::value(&asked)
    }

    pub(super) fn hive_outcome(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        let outcomes = self
            .hive_outcomes
            .as_ref()
            .ok_or_else(|| RpcError::Failed("Outcomes aren’t running here.".into()))?;
        let outcome = if method == methods::APPROVE_HIVE_OUTCOME {
            // Refused here too, whatever let the call through: this is what
            // lets the host run a command.
            if halterio_rpc::caller() == halterio_rpc::Caller::Agent {
                return Err(RpcError::Failed(THE_PERSON_S.into()));
            }
            outcomes.approve(&parse_params(params)?)
        } else {
            let p: crate::hive_outcome::Params = parse_params(params)?;
            outcomes.act(&p.chat_id, p.action)
        }
        .map_err(RpcError::Failed)?;
        RpcReply::value(&serde_json::json!({ "outcome": outcome }))
    }
}
