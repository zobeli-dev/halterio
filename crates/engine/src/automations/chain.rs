//! Chaining (IM34): "When <automation> finishes" starts a run of this one.
//!
//! The link lives on the follower ([`AutomationTrigger`]), so the upstream
//! stays unchanged and one result can start several followers. A settled
//! upstream run whose outcome the trigger names starts one run of each
//! follower, through the normal queue, rate limit and history. Skipped,
//! failed, timed-out and cancelled runs never do, and neither does a
//! `failed` outcome. The event id is `automation:<upstream run id>`.
//!
//! The follower works in its own project and its own fresh checkout. It
//! gets the upstream's name, outcome, summary, branch and chat as
//! `{{previous.*}}` variables and in the `<automation-event>` block, which
//! marks them as data.
//!
//! Saving refuses a cycle and a chain deeper than [`MAX_CHAIN_DEPTH`]; a run
//! also carries its depth, so a definition edited by hand can't loop.

use std::collections::{HashMap, HashSet};

use halterio_proto::automations::{
    Automation, AutomationRun, AutomationTrigger, MAX_CHAIN_DEPTH, Outcome, Trigger,
};

use super::template::{EventData, Vars};

/// The variable that carries a run's place in a chain (0 = not chained).
pub(crate) const DEPTH_VAR: &str = "chain.depth";

/// The chain triggers of `a`.
pub(crate) fn upstreams(a: &Automation) -> impl Iterator<Item = &AutomationTrigger> {
    a.triggers.iter().filter_map(|t| match t {
        Trigger::Automation(t) => Some(t),
        _ => None,
    })
}

/// Whether `trigger` follows `upstream` for a run that found `outcome`.
pub(crate) fn wants(trigger: &AutomationTrigger, upstream: &str, outcome: Outcome) -> bool {
    trigger.automation_id == upstream
        && outcome != Outcome::Failed
        && trigger.outcomes.contains(&outcome)
}

/// A chain trigger's own rules, before the graph is checked.
pub(crate) fn validate_trigger(
    trigger: &AutomationTrigger,
    own_id: &str,
    exists: impl Fn(&str) -> bool,
) -> Result<(), String> {
    let upstream = trigger.automation_id.trim();
    if upstream.is_empty() {
        return Err("Pick the automation to follow".into());
    }
    if upstream == own_id {
        return Err("An automation can’t follow itself".into());
    }
    if !exists(upstream) {
        return Err(
            "The automation this one follows was deleted: pick another or remove the trigger"
                .into(),
        );
    }
    if trigger.outcomes.is_empty() {
        return Err("Pick which results start this automation".into());
    }
    if trigger.outcomes.contains(&Outcome::Failed) {
        return Err("A chain can’t start from a failed run".into());
    }
    Ok(())
}

/// The id a new automation has in the graph before it gets its own.
const NEW: &str = "\u{0}new";

/// Refuse a cycle or a chain deeper than [`MAX_CHAIN_DEPTH`], with
/// `candidate` in place of its saved version (or added, when new).
pub(crate) fn check_graph(all: &[Automation], candidate: &Automation) -> Result<(), String> {
    let own = if candidate.id.is_empty() {
        NEW
    } else {
        candidate.id.as_str()
    };
    // follower → the automations it follows.
    let mut follows: HashMap<&str, Vec<&str>> = HashMap::new();
    for a in all.iter().filter(|a| a.id != own) {
        follows
            .entry(a.id.as_str())
            .or_default()
            .extend(upstreams(a).map(|t| t.automation_id.as_str()));
    }
    follows
        .entry(own)
        .or_default()
        .extend(upstreams(candidate).map(|t| t.automation_id.as_str()));

    /// Hops from `id` up to the furthest root; `Err` on a cycle.
    fn depth<'a>(
        id: &'a str,
        follows: &HashMap<&'a str, Vec<&'a str>>,
        on_path: &mut HashSet<&'a str>,
        memo: &mut HashMap<&'a str, usize>,
    ) -> Result<usize, ()> {
        if let Some(d) = memo.get(id) {
            return Ok(*d);
        }
        if !on_path.insert(id) {
            return Err(());
        }
        let mut deepest = 0;
        for up in follows.get(id).into_iter().flatten() {
            deepest = deepest.max(depth(up, follows, on_path, memo)? + 1);
        }
        on_path.remove(id);
        memo.insert(id, deepest);
        Ok(deepest)
    }

    let mut memo = HashMap::new();
    let ids: Vec<&str> = follows.keys().copied().collect();
    for id in ids {
        match depth(id, &follows, &mut HashSet::new(), &mut memo) {
            Err(()) => {
                return Err(
                    "These automations would start each other in a loop: remove one of the triggers"
                        .into(),
                );
            }
            // `d` counts hops: a chain of N automations has N - 1.
            Ok(d) if d >= MAX_CHAIN_DEPTH => {
                return Err(format!(
                    "A chain can be at most {MAX_CHAIN_DEPTH} automations deep"
                ));
            }
            Ok(_) => {}
        }
    }
    Ok(())
}

/// What a follower's run gets from the upstream run: `{{previous.*}}`
/// variables, the same in the event block, and its own depth.
pub(crate) fn upstream_data(
    upstream: &Automation,
    run: &AutomationRun,
    outcome: Outcome,
    depth: usize,
) -> (Vars, EventData) {
    let mut vars = Vars::default();
    vars.set("previous.name", &upstream.name);
    vars.set("previous.outcome", outcome_word(outcome));
    vars.set(
        "previous.summary",
        run.summary.as_deref().unwrap_or_default(),
    );
    vars.set("previous.branch", run.branch.as_deref().unwrap_or_default());
    vars.set("previous.chat", run.chat_id.as_deref().unwrap_or_default());
    vars.set("previous.runId", &run.id);
    vars.set(DEPTH_VAR, depth.to_string());
    let mut event = EventData::default();
    event.push("The automation that finished", &upstream.name);
    event.push("Its result", outcome_word(outcome));
    if let Some(summary) = &run.summary {
        event.push("Its summary", summary);
    }
    if let Some(branch) = &run.branch {
        event.push("Its branch", branch);
    }
    if let Some(chat) = &run.chat_id {
        event.push("Its session id", chat);
    }
    (vars, event)
}

/// The wire word (`done`, `no_action`, …), as `report_result` takes it.
fn outcome_word(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Done => "done",
        Outcome::Blocked => "blocked",
        Outcome::Failed => "failed",
        Outcome::NoAction => "no_action",
        Outcome::Unknown => "unknown",
    }
}

/// A run's depth in a chain, from its saved variables.
pub(crate) fn depth_of(vars: &serde_json::Value) -> usize {
    vars.get(DEPTH_VAR)
        .and_then(|v| v.as_str())
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::HarnessId;
    use halterio_proto::automations::template;

    fn auto(id: &str, follows: &[&str]) -> Automation {
        let mut a = template("nightly-audit", "p", HarnessId::Codex, "UTC").unwrap();
        a.id = id.into();
        for up in follows {
            a.triggers.push(Trigger::Automation(AutomationTrigger {
                automation_id: (*up).into(),
                outcomes: vec![Outcome::Done],
            }));
        }
        a
    }

    #[test]
    fn a_cycle_is_refused() {
        let all = vec![auto("a", &[]), auto("b", &["a"]), auto("c", &["b"])];
        assert!(check_graph(&all, &auto("d", &["c"])).is_ok());
        let err = check_graph(&all, &auto("a", &["c"])).unwrap_err();
        assert!(err.contains("loop"), "{err}");
        // Following yourself is a cycle too.
        assert!(check_graph(&all, &auto("a", &["a"])).is_err());
    }

    #[test]
    fn chains_are_capped() {
        let mut all = vec![auto("a0", &[])];
        // a0 … a4: five automations in a row, the most there may be.
        let last = MAX_CHAIN_DEPTH - 1;
        for i in 1..=last {
            all.push(auto(&format!("a{i}"), &[&format!("a{}", i - 1)]));
        }
        assert_eq!(all.len(), MAX_CHAIN_DEPTH);
        assert!(check_graph(&all, &all[last].clone()).is_ok());
        // A sixth is refused.
        let mut new = auto("", &[&format!("a{last}")]);
        new.id.clear();
        let err = check_graph(&all, &new).unwrap_err();
        assert!(err.contains("at most"), "{err}");
        // A link added at the top counts the followers below it.
        let root = auto("root", &[]);
        let mut with_root = all.clone();
        with_root.push(root);
        assert!(check_graph(&with_root, &auto("a0", &["root"])).is_err());
    }

    #[test]
    fn only_named_outcomes_fire_and_never_failed() {
        let t = AutomationTrigger {
            automation_id: "up".into(),
            outcomes: vec![Outcome::Done, Outcome::Failed],
        };
        assert!(wants(&t, "up", Outcome::Done));
        assert!(!wants(&t, "up", Outcome::Failed));
        assert!(!wants(&t, "up", Outcome::NoAction));
        assert!(!wants(&t, "other", Outcome::Done));
        let exists = |id: &str| id == "up";
        assert!(
            validate_trigger(&t, "me", exists)
                .unwrap_err()
                .contains("failed")
        );
        let ok = AutomationTrigger {
            automation_id: "up".into(),
            outcomes: vec![Outcome::Done],
        };
        assert!(validate_trigger(&ok, "me", exists).is_ok());
        assert!(
            validate_trigger(&ok, "up", exists)
                .unwrap_err()
                .contains("itself")
        );
        let gone = AutomationTrigger {
            automation_id: "gone".into(),
            outcomes: vec![Outcome::Done],
        };
        assert!(
            validate_trigger(&gone, "me", exists)
                .unwrap_err()
                .contains("deleted")
        );
    }
}
