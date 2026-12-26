//! Side chat results (Phase 7, O5; `docs/design/agent-orchestration.md` §4).
//!
//! A side chat's agent hands its parent a structured result with the MCP
//! `report_result` tool. The child's host stores it as a system entry holding
//! one [`MessagePart::Result`], the way a fork stores its seam, and the
//! parent reads it back from the transcript: `get_chat`, the waits, and the
//! O3 report. The limits and lookups live here so the engine and the MCP
//! server agree on them.

use serde_json::{Value, json};

use crate::MessagePart;
use crate::parts::{MessageStatus, ResultArtifacts, ResultStatus};
use crate::schema::{MessageRole, SessionMessageEntry};

/// Bytes of summary a result keeps; the parent reads it in place of the
/// child's last reply.
pub const RESULT_SUMMARY_MAX: usize = 2048;
pub const RESULT_NOTES_MAX: usize = 2048;
pub const RESULT_FILES_MAX: usize = 200;
const RESULT_FIELD_MAX: usize = 1024;

/// A result as the agent sent it, checked by [`ResultReport::validate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultReport {
    pub status: ResultStatus,
    pub summary: String,
    pub artifacts: ResultArtifacts,
}

impl ResultReport {
    /// Trim the fields and refuse what doesn't fit, with a message the agent
    /// can act on. Refused, not truncated: a cut summary would read as whole.
    pub fn validate(
        status: &str,
        summary: &str,
        mut artifacts: ResultArtifacts,
    ) -> Result<Self, String> {
        let status = ResultStatus::parse(status)
            .ok_or_else(|| format!("status must be done, blocked or failed, not {status:?}"))?;
        let summary = summary.trim().to_owned();
        if summary.is_empty() {
            return Err("summary is empty: say what you did, or what stopped you".into());
        }
        if summary.len() > RESULT_SUMMARY_MAX {
            return Err(format!(
                "summary is {} bytes; keep it under {RESULT_SUMMARY_MAX} (put details in a file and list it in artifacts.files)",
                summary.len()
            ));
        }
        let clean =
            |value: Option<String>| value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
        artifacts.branch = clean(artifacts.branch);
        artifacts.pr_url = clean(artifacts.pr_url);
        artifacts.notes = clean(artifacts.notes);
        artifacts.files = artifacts
            .files
            .into_iter()
            .map(|f| f.trim().to_owned())
            .filter(|f| !f.is_empty())
            .collect();
        if let Some(branch) = &artifacts.branch
            && (branch.len() > RESULT_FIELD_MAX || branch.chars().any(char::is_whitespace))
        {
            return Err(format!("artifacts.branch {branch:?} isn't a branch name"));
        }
        if let Some(url) = &artifacts.pr_url
            && (url.len() > RESULT_FIELD_MAX
                || !(url.starts_with("https://") || url.starts_with("http://"))
                || url.chars().any(char::is_whitespace))
        {
            return Err(format!("artifacts.prUrl {url:?} isn't an http(s) URL"));
        }
        if artifacts
            .notes
            .as_ref()
            .is_some_and(|n| n.len() > RESULT_NOTES_MAX)
        {
            return Err(format!("artifacts.notes is over {RESULT_NOTES_MAX} bytes"));
        }
        if artifacts.files.len() > RESULT_FILES_MAX {
            return Err(format!(
                "artifacts.files lists {} files; list at most {RESULT_FILES_MAX}",
                artifacts.files.len()
            ));
        }
        if let Some(file) = artifacts.files.iter().find(|f| f.len() > RESULT_FIELD_MAX) {
            return Err(format!(
                "artifacts.files has a path over {RESULT_FIELD_MAX} bytes: {:.60}…",
                file
            ));
        }
        Ok(Self {
            status,
            summary,
            artifacts,
        })
    }

    /// The system entry the child's host appends.
    pub fn entry(&self, id: &str, created_at: i64, device_id: &str) -> SessionMessageEntry {
        SessionMessageEntry {
            id: id.to_owned(),
            role: MessageRole::System,
            parts: vec![MessagePart::Result {
                id: id.to_owned(),
                status: self.status,
                summary: self.summary.clone(),
                artifacts: self.artifacts.clone(),
            }],
            created_at,
            device_id: device_id.to_owned(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        }
    }
}

/// A result found in a transcript.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FoundResult<'a> {
    pub entry_id: &'a str,
    /// Epoch millis.
    pub reported_at: i64,
    pub status: ResultStatus,
    pub summary: &'a str,
    pub artifacts: &'a ResultArtifacts,
}

impl FoundResult<'_> {
    /// The tools' JSON shape: `{status, summary, artifacts?, reportedAt}`.
    pub fn to_json(&self) -> Value {
        let mut value = json!({
            "status": self.status.as_str(),
            "summary": self.summary,
            "reportedAt": chrono_iso(self.reported_at),
        });
        if !self.artifacts.is_empty() {
            value["artifacts"] = serde_json::to_value(self.artifacts).unwrap_or(Value::Null);
        }
        value
    }
}

fn chrono_iso(ms: i64) -> Value {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|at| json!(at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)))
        .unwrap_or(Value::Null)
}

fn result_in(entry: &SessionMessageEntry) -> Option<FoundResult<'_>> {
    entry.parts.iter().rev().find_map(|part| match part {
        MessagePart::Result {
            status,
            summary,
            artifacts,
            ..
        } => Some(FoundResult {
            entry_id: &entry.id,
            reported_at: entry.created_at,
            status: *status,
            summary,
            artifacts,
        }),
        _ => None,
    })
}

/// The newest result in the transcript, from any turn.
pub fn latest_result(entries: &[SessionMessageEntry]) -> Option<FoundResult<'_>> {
    entries.iter().rev().find_map(result_in)
}

/// The newest result reported since the last message sent to the chat: the
/// result of the task it is on, or just finished. A result from before the
/// latest message answered an earlier task.
pub fn current_result(entries: &[SessionMessageEntry]) -> Option<FoundResult<'_>> {
    entries
        .iter()
        .rev()
        .take_while(|entry| entry.role != MessageRole::User)
        .find_map(result_in)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(id: &str, role: MessageRole, at: i64) -> SessionMessageEntry {
        SessionMessageEntry {
            id: id.into(),
            role,
            parts: vec![MessagePart::Text {
                id: format!("{id}:t"),
                text: id.into(),
            }],
            created_at: at,
            device_id: "dev".into(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        }
    }

    fn report(status: &str, summary: &str) -> ResultReport {
        ResultReport::validate(status, summary, ResultArtifacts::default()).unwrap()
    }

    #[test]
    fn validation_trims_and_refuses() {
        let ok = ResultReport::validate(
            " done ",
            "  Added the file.  ",
            ResultArtifacts {
                branch: Some(" halterio/x ".into()),
                files: vec![" a.txt ".into(), "  ".into()],
                pr_url: Some("".into()),
                notes: None,
            },
        )
        .unwrap();
        assert_eq!(ok.status, ResultStatus::Done);
        assert_eq!(ok.summary, "Added the file.");
        assert_eq!(ok.artifacts.branch.as_deref(), Some("halterio/x"));
        assert_eq!(ok.artifacts.files, vec!["a.txt".to_owned()]);
        assert_eq!(ok.artifacts.pr_url, None);

        let refused = |status: &str, summary: &str, artifacts: ResultArtifacts| {
            ResultReport::validate(status, summary, artifacts).unwrap_err()
        };
        assert!(refused("no_action", "x", Default::default()).contains("done, blocked or failed"));
        assert!(refused("done", "   ", Default::default()).contains("empty"));
        assert!(
            refused(
                "done",
                &"x".repeat(RESULT_SUMMARY_MAX + 1),
                Default::default()
            )
            .contains("2048")
        );
        assert!(
            ResultReport::validate("done", &"x".repeat(RESULT_SUMMARY_MAX), Default::default())
                .is_ok()
        );
        let url = |u: &str| ResultArtifacts {
            pr_url: Some(u.into()),
            ..Default::default()
        };
        assert!(refused("done", "x", url("javascript:alert(1)")).contains("prUrl"));
        assert!(ResultReport::validate("done", "x", url("https://github.com/o/r/pull/1")).is_ok());
        let branch = ResultArtifacts {
            branch: Some("two words".into()),
            ..Default::default()
        };
        assert!(refused("done", "x", branch).contains("branch"));
    }

    #[test]
    fn current_result_is_only_since_the_last_message() {
        let mut entries = vec![
            message("u1", MessageRole::User, 1),
            message("a1", MessageRole::Assistant, 2),
            report("done", "first").entry("r1", 3, "dev"),
        ];
        assert_eq!(current_result(&entries).unwrap().summary, "first");
        assert_eq!(latest_result(&entries).unwrap().entry_id, "r1");

        // The next task: the old result is history, not this task's.
        entries.push(message("u2", MessageRole::User, 4));
        entries.push(message("a2", MessageRole::Assistant, 5));
        assert!(current_result(&entries).is_none());
        assert_eq!(latest_result(&entries).unwrap().summary, "first");

        // Reported twice in one turn: the newer one counts.
        entries.push(report("blocked", "second").entry("r2", 6, "dev"));
        entries.push(report("done", "third").entry("r3", 7, "dev"));
        let found = current_result(&entries).unwrap();
        assert_eq!((found.summary, found.status), ("third", ResultStatus::Done));
        assert_eq!(found.reported_at, 7);
    }

    #[test]
    fn json_shape() {
        let entry = ResultReport::validate(
            "failed",
            "Tests don't build.",
            ResultArtifacts {
                files: vec!["src/lib.rs".into()],
                ..Default::default()
            },
        )
        .unwrap()
        .entry("r", 0, "dev");
        let entries = [entry];
        let value = latest_result(&entries).unwrap().to_json();
        assert_eq!(value["status"], "failed");
        assert_eq!(value["artifacts"]["files"][0], "src/lib.rs");
        assert!(value["artifacts"].get("branch").is_none());
        assert_eq!(value["reportedAt"], "1970-01-01T00:00:00.000Z");
    }
}
