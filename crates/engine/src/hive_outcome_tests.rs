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
