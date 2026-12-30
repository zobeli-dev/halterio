use super::*;
use halterio_proto::chat_continuation::RefusalCode;

const CODEX: HarnessId = HarnessId::Codex;

fn descriptor(id: HarnessId, installed: bool, enabled: bool, holds: bool) -> HarnessDescriptor {
    serde_json::from_value(serde_json::json!({
        "id": id,
        "name": "Agent",
        "supportsSteering": false,
        "steeringMode": "turn-boundary",
        "reasoningLevels": [],
        "installed": installed,
        "enabled": enabled,
        "enforcesSandbox": holds,
    }))
    .unwrap()
}

fn accounts(rows: serde_json::Value) -> Option<AgentAccountsSnapshot> {
    Some(serde_json::from_value(serde_json::json!({ "accounts": rows, "warnings": [] })).unwrap())
}

fn account(active: bool, sign_in_needed: bool) -> serde_json::Value {
    serde_json::json!({
        "id": "a", "harness": CODEX, "email": null, "planLabel": null,
        "active": active, "signInNeeded": sign_in_needed,
    })
}

/// Codex, installed, on, signed in and able to hold a level.
fn agents() -> ComputerAgents {
    ComputerAgents {
        harnesses: vec![descriptor(CODEX, true, true, true)],
        accounts: accounts(serde_json::json!([account(true, false)])),
        keys: Some(Vec::new()),
    }
}

fn config(harness: HarnessId, sandbox: SandboxLevel) -> ChatConfig {
    ChatConfig {
        harness,
        model: None,
        reasoning: None,
        model_options: Default::default(),
        sandbox,
        account: None,
    }
}

fn refused(
    agents: &ComputerAgents,
    config: &ChatConfig,
    held: Option<SandboxLevel>,
) -> Option<RefusalCode> {
    agents
        .refusal(Some(config), held, "Studio")
        .map(|refusal| refusal.code)
}

#[test]
fn an_agent_goes_on_only_where_it_can_run() {
    let codex = config(CODEX, SandboxLevel::DangerFullAccess);
    let with = |change: &dyn Fn(&mut ComputerAgents)| {
        let mut agents = agents();
        change(&mut agents);
        refused(&agents, &codex, None)
    };
    assert_eq!(with(&|_| ()), None);
    let missing = Some(RefusalCode::AgentNotInstalled);
    assert_eq!(with(&|a| a.harnesses.clear()), missing);
    assert_eq!(with(&|a| a.harnesses[0].installed = false), missing);
    assert_eq!(
        with(&|a| a.harnesses[0].enabled = Some(false)),
        Some(RefusalCode::AgentTurnedOff)
    );
    // A session with no config of its own runs on Claude Code.
    assert_eq!(
        agents().refusal(None, None, "Studio").map(|r| r.code),
        missing
    );
}

#[test]
fn a_sign_in_that_doesnt_work_or_cant_be_read_isnt_one() {
    let codex = config(CODEX, SandboxLevel::DangerFullAccess);
    let with = |accounts, keys| {
        refused(
            &ComputerAgents {
                accounts,
                keys,
                ..agents()
            },
            &codex,
            None,
        )
    };
    let none = || Some(Vec::new());
    let out = Some(RefusalCode::AgentSignedOut);
    let unknown = Some(RefusalCode::AgentUnknown);
    let nobody = || accounts(serde_json::json!([]));
    assert_eq!(with(nobody(), none()), out);
    let row = |active, needed| accounts(serde_json::json!([account(active, needed)]));
    assert_eq!(with(row(false, false), none()), out);
    assert_eq!(
        with(row(true, true), none()),
        out,
        "its login stopped working"
    );
    assert_eq!(with(None, none()), unknown);
    // A key saved for Cloud covers it, whatever the machine says.
    for on_the_machine in [nobody(), None] {
        assert_eq!(with(on_the_machine, Some(vec![CODEX])), None);
    }
    assert_eq!(with(nobody(), None), unknown, "the vault didn't answer");
    assert_eq!(with(row(true, false), None), None);

    // Halterio doesn't track this one's sign-in.
    let untracked = ComputerAgents {
        harnesses: vec![descriptor(HarnessId::OhMyPi, true, true, false)],
        accounts: None,
        keys: none(),
    };
    let omp = config(HarnessId::OhMyPi, SandboxLevel::DangerFullAccess);
    assert_eq!(refused(&untracked, &omp, None), None);
}

#[test]
fn a_promised_level_needs_an_agent_that_holds_it() {
    use SandboxLevel::{DangerFullAccess, ReadOnly, WorkspaceWrite};
    let loose = ComputerAgents {
        harnesses: vec![descriptor(CODEX, true, true, false)],
        ..agents()
    };
    let no = Some(RefusalCode::LevelNotHeld);
    for (level, held, refusal) in [
        (ReadOnly, None, no),
        // A plain default, never promised.
        (WorkspaceWrite, None, None),
        (DangerFullAccess, None, None),
        (DangerFullAccess, Some(WorkspaceWrite), no),
        (DangerFullAccess, Some(ReadOnly), no),
        (DangerFullAccess, Some(DangerFullAccess), None),
    ] {
        let codex = config(CODEX, level);
        assert_eq!(refused(&loose, &codex, held), refusal, "{level:?} {held:?}");
        assert_eq!(refused(&agents(), &codex, held), None);
    }
    // The stricter of the two, and that it can't be changed.
    let said = loose
        .refusal(
            Some(&config(CODEX, WorkspaceWrite)),
            Some(ReadOnly),
            "Studio",
        )
        .unwrap()
        .message;
    assert!(said.contains("Read only"), "{said}");
    assert!(said.contains("has to stay at it"), "{said}");
}

/// A Cloud chat still goes ahead when nobody can say who is signed in: the
/// person is there and sees its first run.
#[test]
fn a_cloud_chat_counts_an_unknown_sign_in_as_ready() {
    let unknown = ComputerAgents {
        accounts: None,
        keys: None,
        ..agents()
    };
    assert_eq!(unknown.ready(), [CODEX]);
    let nobody = ComputerAgents {
        accounts: accounts(serde_json::json!([])),
        ..agents()
    };
    assert!(nobody.ready().is_empty());
}

/// Also in the projects pinned to an account, and an answer that is no
/// snapshot at all is only one that can't be read.
#[test]
fn accounts_of_agents_only_another_build_knows_are_passed_over() {
    let read = known_accounts(serde_json::json!({
        "accounts": [account(true, false)],
        "warnings": [],
        "projectAccounts": [
            { "project": "app", "harness": "brand-new", "accountId": "b" },
            { "project": "app", "harness": CODEX, "accountId": "a" },
        ],
    }))
    .unwrap();
    assert_eq!(read.accounts.len(), 1);
    assert_eq!(read.project_accounts.len(), 1);
    assert_eq!(read.project_accounts[0].harness, CODEX);
    for other in [
        serde_json::json!([]),
        serde_json::json!("no"),
        serde_json::json!(null),
        serde_json::json!({}),
    ] {
        assert!(known_accounts(other).is_none());
    }
}
