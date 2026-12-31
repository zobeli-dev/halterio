use super::*;
use halterio_proto::hive::OutcomeProposal;

fn stored(measuring: bool) -> BTreeMap<String, Kept> {
    let proposal: OutcomeProposal = serde_json::from_value(serde_json::json!({
        "title": "Flaky failures", "better": "lower", "command": "echo 8",
    }))
    .unwrap();
    let mut kept = Kept::new(proposal.into_outcome("b", "o1".into(), Utc::now()));
    kept.outcome.measuring = measuring;
    kept.attempted_at = Some(Utc::now());
    BTreeMap::from([("b".to_owned(), kept)])
}

#[test]
fn a_measurement_the_engine_didn_t_outlive_is_one_failed_attempt() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(STORE_FILE);
    assert!(read_store(&path).is_empty(), "no file yet");
    std::fs::write(&path, serde_json::to_vec(&stored(true)).unwrap()).unwrap();
    let kept = &read_store(&path)["b"];
    assert!(!kept.outcome.measuring);
    assert_eq!(kept.outcome.failures, 1);
    assert!(kept.attempted_at.is_some(), "it isn't tried again at once");
    std::fs::write(&path, serde_json::to_vec(&stored(false)).unwrap()).unwrap();
    assert_eq!(read_store(&path), stored_like(&read_store(&path)));
    assert_eq!(read_store(&path)["b"].outcome.failures, 0);
}

fn stored_like(kept: &BTreeMap<String, Kept>) -> BTreeMap<String, Kept> {
    serde_json::from_str(&serde_json::to_string(kept).unwrap()).unwrap()
}

#[test]
fn a_file_that_can_t_be_read_is_kept_beside() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(STORE_FILE);
    std::fs::write(&path, "{ not json").unwrap();
    assert!(read_store(&path).is_empty());
    assert_eq!(
        std::fs::read_to_string(path.with_extension("json.unreadable")).unwrap(),
        "{ not json"
    );
}

/// Stopping a measurement can't take back a result it already has: the result
/// is only waiting for its turn to be written down. It isn't, so the person
/// still hears that the approval ended, and the number doesn't count.
#[tokio::test]
async fn a_result_that_comes_after_the_approval_ended_is_dropped() {
    let temp = tempfile::tempdir().unwrap();
    let core = crate::EngineCore::assemble_with_profile(
        crate::EngineProfile::local(temp.path()).unwrap(),
        Arc::new(crate::HarnessRegistry::new()),
        halterio_proto::HarnessId::Codex,
        None,
    )
    .unwrap();
    let folder = temp.path().join("repo");
    std::fs::create_dir(&folder).unwrap();
    let folder = folder.to_str().unwrap().to_owned();
    core.workspace
        .create_chat(
            "bug",
            None,
            Some(&core.device_id),
            None,
            Some(folder.clone()),
        )
        .unwrap();
    core.workspace
        .set_hive_bug("bug", halterio_proto::hive::Species::Ant, &[], &[])
        .unwrap();
    let outcomes = &core.hive_outcomes;
    let act =
        |action: serde_json::Value| outcomes.act("bug", serde_json::from_value(action).unwrap());
    let id = act(serde_json::json!({"kind": "propose", "proposal": {
        "title": "Flaky failures", "better": "lower", "command": "echo 8"}}))
    .unwrap()
    .unwrap()
    .id;
    let approval = serde_json::json!({"chatId": "bug", "id": id, "command": "echo 8"});
    let approved = outcomes
        .approve(&serde_json::from_value(approval).unwrap())
        .unwrap()
        .unwrap();
    assert!(approved.measuring);

    // Nothing here awaits, so the measurement's own task hasn't run yet: its
    // result is the one given below.
    let mut held: halterio_proto::RunRequest = serde_json::from_value(serde_json::json!({
        "prompt": "go", "cwd": folder, "sandbox": "workspace-write",
    }))
    .unwrap();
    held.env
        .insert(halterio_proto::SANDBOX_ENFORCED_ENV.into(), "1".into());
    drop(core.sessions.enforcement().run_started("bug", &mut held));
    act(serde_json::json!({"kind": "measureNow", "id": id})).unwrap_err();
    outcomes.measured("bug", &id, Some(Ok("8\n".into())));

    let told = act(serde_json::json!({"kind": "get"})).unwrap().unwrap();
    assert_eq!(told.failure.as_deref(), Some(decide::DISTRUSTED));
    assert_eq!(told.failures, halterio_proto::hive::FAILURES_BEFORE_ASKING);
    assert!(told.points.is_empty(), "{:?}", told.points);
    assert!(!told.measuring);
    outcomes.shutdown().await;
    core.sessions.shutdown().await;
}
