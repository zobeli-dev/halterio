//! Model catalog + effort mapping for Codex, ported from halterio's
//! `packages/harness/src/codex.ts`.
//!
//! The live catalog comes from the app server's paginated `model/list`
//! (experimentalApi). This snapshot is the failure/offline fallback, kept in
//! newest-first order so a picker remains useful when discovery cannot run.

use halterio_proto::{
    Model, ModelOption, ModelOptionChoice, ReasoningLevel, RunRequest, SandboxLevel,
};

/// The unified reasoning ladder Codex accepts (`minimal` is offered but clamped
/// on the wire — see [`to_effort`]).
pub(crate) const REASONING_LEVELS: &[ReasoningLevel] = &[
    ReasoningLevel::Minimal,
    ReasoningLevel::Low,
    ReasoningLevel::Medium,
    ReasoningLevel::High,
    ReasoningLevel::XHigh,
    ReasoningLevel::Max,
    ReasoningLevel::Ultra,
];

/// Codex's API rejects `minimal` when default tools (web_search, image_gen)
/// are enabled, and doesn't know Claude's ultracode/ultrathink modes. It DOES
/// accept `max` and `ultra` natively (gpt-5.6+), so those pass straight
/// through — only the levels Codex can't take are clamped to the nearest
/// effort (port of codex.ts `toEffort`).
pub(crate) fn to_effort(reasoning: Option<ReasoningLevel>) -> Option<&'static str> {
    Some(match reasoning? {
        ReasoningLevel::Minimal | ReasoningLevel::Low => "low",
        ReasoningLevel::Medium => "medium",
        ReasoningLevel::High => "high",
        ReasoningLevel::XHigh | ReasoningLevel::Ultracode | ReasoningLevel::Ultrathink => "xhigh",
        ReasoningLevel::Max => "max",
        ReasoningLevel::Ultra => "ultra",
    })
}

/// Codex's `persistent` effort ("Keep working on long-running tasks"), which
/// only some models list. It is a switch beside the ladder and not a
/// [`ReasoningLevel`]: apps up to 0.13.0 read a model list and a session's
/// config strictly, so one level they don't know would cost them the whole
/// list. They draw any switch. Newer apps list it as the last reasoning level,
/// since it takes the level's place.
pub(crate) const PERSISTENT: &str = "persistent";

pub(crate) fn persistent() -> ModelOption {
    ModelOption {
        id: PERSISTENT.into(),
        label: "Persistent".into(),
        choices: vec![
            ModelOptionChoice {
                id: "off".into(),
                label: "Off".into(),
            },
            ModelOptionChoice {
                id: "on".into(),
                label: "On".into(),
            },
        ],
        default_choice: "off".into(),
    }
}

/// The `effort` a request's turns run at: `persistent` with its switch on
/// (Codex takes one effort, so it stands in for the picked level), else the
/// level.
pub(crate) fn effort(request: &RunRequest) -> Option<&'static str> {
    match request.model_options.get(PERSISTENT) {
        Some(switch) if switch == "on" => Some(PERSISTENT),
        _ => to_effort(request.reasoning),
    }
}

/// `thread/start`'s `sandbox` param (kebab-case wire words).
pub(crate) fn sandbox_mode(sandbox: SandboxLevel) -> &'static str {
    match sandbox {
        SandboxLevel::ReadOnly => "read-only",
        SandboxLevel::WorkspaceWrite => "workspace-write",
        SandboxLevel::DangerFullAccess => "danger-full-access",
    }
}

/// `turn/start`'s `sandboxPolicy.type` (camelCase variant of the same policy).
pub(crate) fn sandbox_policy_type(sandbox: SandboxLevel) -> &'static str {
    match sandbox {
        SandboxLevel::ReadOnly => "readOnly",
        SandboxLevel::WorkspaceWrite => "workspaceWrite",
        SandboxLevel::DangerFullAccess => "dangerFullAccess",
    }
}

/// `turn/start`'s full `sandboxPolicy` object, for a run held to its level
/// (an ordinary chat runs `dangerFullAccess`). Both sandboxes are offline:
/// Codex's sandbox reads the whole disk and can't exclude a path, so with
/// the network on, one injected command could send the engine's data folder
/// (the account session, this computer's identity key, the IPC tokens) or
/// the person's credentials anywhere. The cost: `gh`, package installs and
/// web fetches fail inside an enforced Codex run, with no escalation under
/// approval "never" (Claude Code keeps the network and closes those reads
/// instead). The run's own model traffic and MCP servers are Codex's, not
/// the sandbox's, and keep working. Workspace-write also opens
/// `write_roots`, the git paths a commit from a linked worktree needs
/// ([`crate::sandbox::git_write_paths`]); Codex keeps `.git` read-only
/// inside the working directory itself, so a plain checkout edits files but
/// doesn't commit.
pub(crate) fn sandbox_policy_value(
    sandbox: SandboxLevel,
    write_roots: &[std::path::PathBuf],
) -> serde_json::Value {
    let mut policy = serde_json::Map::new();
    policy.insert("type".into(), sandbox_policy_type(sandbox).into());
    match sandbox {
        SandboxLevel::ReadOnly => {
            policy.insert("networkAccess".into(), false.into());
        }
        SandboxLevel::WorkspaceWrite => {
            policy.insert("networkAccess".into(), false.into());
            policy.insert("writableRoots".into(), serde_json::json!(write_roots));
        }
        SandboxLevel::DangerFullAccess => {}
    }
    serde_json::Value::Object(policy)
}

/// Config overrides for a held run (review F2-5): the sandbox makes shell
/// commands offline, but Codex's own web search, apps (ChatGPT connectors),
/// browser and JS REPL reach the network outside it. Off, as a title run
/// has them. Its commands also get no login shell, nor a snapshot of one:
/// the person's startup files export their tokens (on a Boat machine, all
/// the secrets they keep there), which
/// [`crate::sandbox::withhold_credentials`] took out of the environment
/// (and keeps out of the shells that are left).
pub(crate) fn held_run_overrides() -> serde_json::Map<String, serde_json::Value> {
    [
        ("web_search", serde_json::json!("disabled")),
        ("features.apps", serde_json::json!(false)),
        ("features.browser_use", serde_json::json!(false)),
        ("features.js_repl", serde_json::json!(false)),
        ("allow_login_shell", serde_json::json!(false)),
        ("features.shell_snapshot", serde_json::json!(false)),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_owned(), value))
    .collect()
}

const ULTRA_LADDER: &[ReasoningLevel] = &[
    ReasoningLevel::Low,
    ReasoningLevel::Medium,
    ReasoningLevel::High,
    ReasoningLevel::XHigh,
    ReasoningLevel::Max,
    ReasoningLevel::Ultra,
];

const MAX_LADDER: &[ReasoningLevel] = &[
    ReasoningLevel::Low,
    ReasoningLevel::Medium,
    ReasoningLevel::High,
    ReasoningLevel::XHigh,
    ReasoningLevel::Max,
];

const XHIGH_LADDER: &[ReasoningLevel] = &[
    ReasoningLevel::Low,
    ReasoningLevel::Medium,
    ReasoningLevel::High,
    ReasoningLevel::XHigh,
];

/// The service-tier select the app server reports per model (`serviceTiers` /
/// `additionalSpeedTiers` in `model/list`); "default" means Standard and is
/// omitted from the wire params entirely.
fn service_tier() -> ModelOption {
    ModelOption {
        id: "serviceTier".into(),
        label: "Service tier".into(),
        choices: vec![
            ModelOptionChoice {
                id: "default".into(),
                label: "Standard".into(),
            },
            ModelOptionChoice {
                id: "fast".into(),
                label: "Fast".into(),
            },
        ],
        default_choice: "default".into(),
    }
}

fn model(
    id: &str,
    label: &str,
    description: &str,
    ladder: &[ReasoningLevel],
    options: Vec<ModelOption>,
) -> Model {
    Model {
        id: id.into(),
        label: label.into(),
        description: (!description.is_empty()).then(|| description.into()),
        reasoning_levels: ladder.to_vec(),
        options,
    }
}

/// The curated fallback catalog: newest family first, with efforts as the
/// app server reports them. Daybreak Blue reports NO service tiers, so it
/// carries no trait — sending `serviceTier: priority` for it would be
/// rejected. The live `model/list` remains authoritative whenever available.
pub(crate) fn static_models() -> Vec<Model> {
    vec![
        model(
            "gpt-6-astra",
            "GPT-6-Astra",
            "Our most capable model for complex, demanding work.",
            ULTRA_LADDER,
            vec![service_tier()],
        ),
        model(
            "gpt-5.6-sol",
            "GPT-5.6-Sol",
            "Frontier reasoning flagship",
            ULTRA_LADDER,
            vec![service_tier()],
        ),
        model(
            "gpt-5.6-terra",
            "GPT-5.6-Terra",
            "Deep multi-step agentic work",
            ULTRA_LADDER,
            vec![service_tier()],
        ),
        model(
            "gpt-5.6-luna",
            "GPT-5.6-Luna",
            "Fast frontier model",
            MAX_LADDER,
            vec![service_tier()],
        ),
        model(
            "gpt-daybreak-blue-latest",
            "Daybreak Blue",
            "Frontier model for defensive cybersecurity work",
            ULTRA_LADDER,
            Vec::new(),
        ),
        model(
            "gpt-5.5",
            "GPT-5.5",
            "Previous generation flagship",
            XHIGH_LADDER,
            vec![service_tier()],
        ),
        model(
            "gpt-5.4",
            "GPT-5.4",
            "Reliable general coding",
            XHIGH_LADDER,
            vec![service_tier()],
        ),
        model(
            "gpt-5.4-mini",
            "GPT-5.4-Mini",
            "Small, fast and capable",
            XHIGH_LADDER,
            vec![service_tier()],
        ),
        model(
            "gpt-5.3-codex-spark",
            "GPT-5.3-Codex-Spark",
            "Ultra-fast lightweight coding",
            XHIGH_LADDER,
            vec![service_tier()],
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sandboxes_are_offline_and_open_only_the_git_roots() {
        let roots = vec![std::path::PathBuf::from("/repo/.git/objects")];
        assert_eq!(
            sandbox_policy_value(SandboxLevel::ReadOnly, &roots),
            serde_json::json!({ "type": "readOnly", "networkAccess": false })
        );
        assert_eq!(
            sandbox_policy_value(SandboxLevel::WorkspaceWrite, &roots),
            serde_json::json!({
                "type": "workspaceWrite",
                "networkAccess": false,
                "writableRoots": ["/repo/.git/objects"],
            })
        );
        assert_eq!(
            sandbox_policy_value(SandboxLevel::DangerFullAccess, &roots),
            serde_json::json!({ "type": "dangerFullAccess" })
        );
        // F2-5: and Codex's own ways out (search, apps, browser, JS) are off.
        assert_eq!(
            serde_json::Value::Object(held_run_overrides()),
            serde_json::json!({
                "web_search": "disabled",
                "features.apps": false,
                "features.browser_use": false,
                "features.js_repl": false,
                "allow_login_shell": false,
                "features.shell_snapshot": false,
            })
        );
    }

    #[test]
    fn effort_clamps_like_codex_ts() {
        assert_eq!(to_effort(None), None);
        assert_eq!(to_effort(Some(ReasoningLevel::Minimal)), Some("low"));
        assert_eq!(to_effort(Some(ReasoningLevel::Ultracode)), Some("xhigh"));
        assert_eq!(to_effort(Some(ReasoningLevel::Ultrathink)), Some("xhigh"));
        assert_eq!(to_effort(Some(ReasoningLevel::Max)), Some("max"));
        assert_eq!(to_effort(Some(ReasoningLevel::Ultra)), Some("ultra"));
    }

    #[test]
    fn the_persistent_switch_stands_in_for_the_level() {
        let request = |switch: Option<&str>| -> RunRequest {
            serde_json::from_value(serde_json::json!({
                "prompt": "go", "model": "gpt-6.3-astra", "reasoning": "high",
                "modelOptions": switch.map_or(serde_json::json!({}), |on| {
                    serde_json::json!({ PERSISTENT: on })
                }),
                "cwd": "", "sandbox": "read-only",
            }))
            .unwrap()
        };
        assert_eq!(effort(&request(None)), Some("high"));
        assert_eq!(effort(&request(Some("off"))), Some("high"));
        assert_eq!(effort(&request(Some("on"))), Some("persistent"));
    }

    #[test]
    fn catalog_is_newest_first_with_service_tiers() {
        let models = static_models();
        assert_eq!(models.len(), 9);
        assert_eq!(models[0].id, "gpt-6-astra");
        assert!(models[0].reasoning_levels.contains(&ReasoningLevel::Ultra));
        assert!(!models[5].reasoning_levels.contains(&ReasoningLevel::Max));
        for m in &models {
            let tier = m.options.iter().find(|o| o.id == "serviceTier");
            // Daybreak Blue reports no service tiers on the wire.
            if m.id == "gpt-daybreak-blue-latest" {
                assert!(tier.is_none(), "{} must not carry serviceTier", m.id);
            } else {
                assert!(tier.is_some(), "{} missing serviceTier", m.id);
            }
        }
    }

    #[test]
    fn daybreak_blue_rides_the_full_ultra_ladder() {
        let models = static_models();
        let daybreak = models
            .iter()
            .find(|m| m.id == "gpt-daybreak-blue-latest")
            .expect("daybreak blue in catalog");
        assert_eq!(daybreak.label, "Daybreak Blue");
        assert!(daybreak.reasoning_levels.contains(&ReasoningLevel::Ultra));
        assert!(daybreak.options.is_empty());
    }
}
