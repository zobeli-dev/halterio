//! Sessions' Cloud sandboxes (docs/design/cloud-sandboxes.md) in
//! `preferences` rows: `cloud-sandbox:<chatId>` holds one session's
//! [`SessionSandbox`], field by field. Only the session's host writes them,
//! on state changes, so per-field LWW never splits a record. Nothing acts on
//! a row: the host keeps its own state, and the row is what the apps show.

use super::*;
use halterio_proto::cloud_sandbox::{ROW_PREFIX, SessionSandbox};
use halterio_proto::cloud_sandbox_fit::RECORD_MAX;

fn row_id(chat_id: &str) -> Result<String, DocError> {
    let id = format!("{ROW_PREFIX}{chat_id}");
    if chat_id.is_empty()
        || id.len() > 256
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:@/-".contains(&b))
    {
        return Err(DocError::Schema("Invalid session ID".into()));
    }
    Ok(id)
}

fn parse(row: &RegistryRow, chat_id: &str) -> Option<SessionSandbox> {
    let mut fields: serde_json::Map<String, Value> = row
        .fields
        .clone()
        .into_iter()
        .filter(|(_, value)| !value.is_null())
        .collect();
    fields.insert("sessionId".into(), json!(chat_id));
    match serde_json::from_value(Value::Object(fields)) {
        Ok(record) => Some(record),
        Err(error) => {
            tracing::warn!(row = %row.id, %error, "skipping a malformed sandbox row");
            None
        }
    }
}

/// Fields a record may leave out; written as null so a later write clears
/// what an earlier one set.
const OPTIONAL: [&str; 14] = [
    "sandboxId",
    "message",
    "machine",
    "cores",
    "memoryGb",
    "rate",
    "run",
    "runs",
    "ports",
    "heldPatch",
    "name",
    "others",
    "moreSandboxes",
    "moreAtWork",
];

impl RegistryDoc {
    /// Every session's sandbox record, sessions that no longer exist left
    /// out.
    pub fn cloud_sandboxes(&self) -> Vec<SessionSandbox> {
        let mut records: Vec<SessionSandbox> = self
            .overlay_rows(KIND_PREFERENCES)
            .iter()
            .filter_map(|row| {
                let id = row.id.strip_prefix(ROW_PREFIX)?;
                self.row_exists(KIND_CHATS, id)
                    .then(|| parse(row, id))
                    .flatten()
            })
            .collect();
        records.sort_by(|a, b| a.session_id.cmp(&b.session_id));
        records
    }

    pub fn cloud_sandbox(&self, chat_id: &str) -> Option<SessionSandbox> {
        let row = self.overlay_row(KIND_PREFERENCES, &row_id(chat_id).ok()?)?;
        parse(&row, chat_id)
    }

    /// Write `record` whole: a field it leaves out is cleared. One too long
    /// for a row is cut to what fits, and says how much it leaves out.
    pub fn put_cloud_sandbox(&mut self, record: &SessionSandbox) -> Result<(), DocError> {
        let id = row_id(&record.session_id)?;
        if !self.row_exists(KIND_CHATS, &record.session_id) {
            return Err(DocError::Schema("Session no longer exists".into()));
        }
        let Value::Object(mut set) = serde_json::to_value(record.fitted(RECORD_MAX))
            .map_err(|e| DocError::Schema(e.to_string()))?
        else {
            return Err(DocError::Schema(
                "A sandbox record must be an object".into(),
            ));
        };
        set.remove("sessionId");
        let mut set: BTreeMap<String, Value> = set.into_iter().collect();
        for optional in OPTIONAL {
            set.entry(optional.into()).or_insert(Value::Null);
        }
        self.write(KIND_PREFERENCES, &id, OpKind::Upsert, set);
        Ok(())
    }

    pub fn clear_cloud_sandbox(&mut self, chat_id: &str) {
        if let Ok(id) = row_id(chat_id)
            && self.row_exists(KIND_PREFERENCES, &id)
        {
            self.delete_row_ops(&[(KIND_PREFERENCES, id.as_str())]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::cloud_sandbox::{
        ChangedFile, FileChange, HeldPatch, SandboxPort, SandboxRunSummary, SessionSandboxState,
    };

    fn doc_with_chat(id: &str) -> RegistryDoc {
        let chat = serde_json::from_value(json!({
            "id": id, "deviceId": "dev-a", "title": "t", "archived": false,
            "createdAt": "2026-12-08T00:00:00Z",
        }))
        .unwrap();
        let mut doc = RegistryDoc::new("dev-a");
        doc.upsert_chat(&chat).unwrap();
        doc
    }

    #[test]
    fn a_record_round_trips_and_a_later_write_clears_what_it_leaves_out() {
        let mut doc = doc_with_chat("c");
        let mut record = SessionSandbox {
            session_id: "c".into(),
            sandbox_id: Some("sb-1".into()),
            host_device_id: "dev-a".into(),
            state: SessionSandboxState::Running,
            machine: Some("large".into()),
            cores: Some(8),
            memory_gb: Some(16.0),
            run: Some(SandboxRunSummary {
                id: "r-1".into(),
                command: "cargo test".into(),
                started_at: 5,
                ..Default::default()
            }),
            live_runs: 1,
            ports: vec![SandboxPort {
                port: 3000,
                url: "https://p.example".into(),
            }],
            seconds: 120.0,
            held_patch: Some(HeldPatch {
                run_id: "r-0".into(),
                files: vec![ChangedFile {
                    path: "Cargo.lock".into(),
                    change: FileChange::Modified,
                    binary: false,
                }],
                at: 4,
                ..Default::default()
            }),
            updated_at: 6,
            ..Default::default()
        };
        doc.put_cloud_sandbox(&record).unwrap();
        assert_eq!(doc.cloud_sandbox("c"), Some(record.clone()));
        assert_eq!(doc.cloud_sandboxes(), [record.clone()]);

        // A second sandbox of the session rides along, and goes again.
        record.others = vec![SessionSandbox {
            session_id: "c".into(),
            name: Some("b".into()),
            state: SessionSandboxState::Idle,
            ..Default::default()
        }];
        doc.put_cloud_sandbox(&record).unwrap();
        assert_eq!(doc.cloud_sandbox("c"), Some(record.clone()));
        record.others.clear();

        record.state = SessionSandboxState::Stopped;
        record.held_patch = None;
        record.ports.clear();
        record.run = None;
        doc.put_cloud_sandbox(&record).unwrap();
        assert_eq!(doc.cloud_sandbox("c"), Some(record));
    }

    /// Whatever a session's agent makes, its row's write fits the edge's
    /// limit: one that doesn't takes everything pushed beside it down.
    #[test]
    fn a_session_with_hundreds_of_sandboxes_is_one_row_the_edge_takes() {
        let one = |n: usize| {
            let run = SandboxRunSummary {
                id: format!("r-{n}"),
                command: "cargo test --workspace -- --skip slow ".repeat(13),
                started_at: 1_766_400_000_000,
                ..Default::default()
            };
            SessionSandbox {
                session_id: "c".into(),
                sandbox_id: Some(format!("sb-0b7a9f3e-95a4-4f0e-8a3b-{n:012}")),
                host_device_id: "dev-a".into(),
                state: SessionSandboxState::Running,
                run: Some(run.clone()),
                runs: vec![run; 10],
                name: (n > 0).then(|| format!("shard-{n}")),
                ..Default::default()
            }
        };
        for count in [1, 8, 50, 300] {
            let mut doc = doc_with_chat("c");
            doc.put_cloud_sandbox(&SessionSandbox {
                others: (1..count).map(one).collect(),
                ..one(0)
            })
            .unwrap();
            let batches = doc.take_pushable();
            assert_eq!(batches.len(), 2, "{count}: the chat, and its sandboxes");
            assert_eq!(batches[1].ops.len(), 1, "{count}: written whole");
            assert!(batches.iter().flat_map(|b| &b.ops).all(fits_op_budget));
            let record = doc.cloud_sandbox("c").unwrap();
            assert_eq!(record.count(), count);
            assert_eq!(record.more_at_work, record.more_sandboxes);
        }
    }

    #[test]
    fn clearing_removes_it_and_a_gone_session_has_none() {
        let mut doc = doc_with_chat("c");
        let record = SessionSandbox {
            session_id: "c".into(),
            ..Default::default()
        };
        doc.put_cloud_sandbox(&record).unwrap();
        doc.clear_cloud_sandbox("c");
        assert_eq!(doc.cloud_sandbox("c"), None);
        assert!(
            doc.put_cloud_sandbox(&SessionSandbox {
                session_id: "gone".into(),
                ..Default::default()
            })
            .is_err()
        );
        assert!(doc.goals().is_empty());
    }
}
