//! Sessions' goals (IM3, docs/design/goals.md) in `preferences` rows:
//! `goal:<chatId>` holds one session's [`SessionGoal`], field by field. Only
//! the session's host writes them, so per-field LWW never splits a goal.

use super::*;
use halterio_proto::goals::{GOAL_PREFIX, SessionGoal};

fn row_id(chat_id: &str) -> Result<String, DocError> {
    let id = format!("{GOAL_PREFIX}{chat_id}");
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

fn parse(row: &RegistryRow, chat_id: &str) -> Option<SessionGoal> {
    let mut fields: serde_json::Map<String, Value> = row.fields.clone().into_iter().collect();
    fields.insert("sessionId".into(), json!(chat_id));
    match serde_json::from_value(Value::Object(fields)) {
        Ok(goal) => Some(goal),
        Err(error) => {
            tracing::warn!(row = %row.id, %error, "skipping a malformed goal row");
            None
        }
    }
}

impl RegistryDoc {
    /// Every session's goal, sessions that no longer exist left out.
    pub fn goals(&self) -> Vec<SessionGoal> {
        let mut goals: Vec<SessionGoal> = self
            .overlay_rows(KIND_PREFERENCES)
            .iter()
            .filter_map(|row| {
                let id = row.id.strip_prefix(GOAL_PREFIX)?;
                self.row_exists(KIND_CHATS, id)
                    .then(|| parse(row, id))
                    .flatten()
            })
            .collect();
        goals.sort_by(|a, b| a.session_id.cmp(&b.session_id));
        goals
    }

    pub fn goal(&self, chat_id: &str) -> Option<SessionGoal> {
        let row = self.overlay_row(KIND_PREFERENCES, &row_id(chat_id).ok()?)?;
        parse(&row, chat_id)
    }

    /// Write `goal` whole: a field it leaves out is cleared.
    pub fn put_goal(&mut self, goal: &SessionGoal) -> Result<(), DocError> {
        let id = row_id(&goal.session_id)?;
        if !self.row_exists(KIND_CHATS, &goal.session_id) {
            return Err(DocError::Schema("Session no longer exists".into()));
        }
        let Value::Object(mut set) =
            serde_json::to_value(goal).map_err(|e| DocError::Schema(e.to_string()))?
        else {
            return Err(DocError::Schema("A goal must be an object".into()));
        };
        set.remove("sessionId");
        let mut set: BTreeMap<String, Value> = set.into_iter().collect();
        for optional in ["reason", "summary", "endedAt"] {
            set.entry(optional.into()).or_insert(Value::Null);
        }
        self.write(KIND_PREFERENCES, &id, OpKind::Upsert, set);
        Ok(())
    }

    pub fn clear_goal(&mut self, chat_id: &str) {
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
    use halterio_proto::goals::{GoalPause, GoalStatus};

    fn doc_with_chat(id: &str) -> RegistryDoc {
        let chat = serde_json::from_value(json!({
            "id": id, "deviceId": "dev-a", "title": "t", "archived": false,
            "createdAt": "2026-10-30T00:00:00Z",
        }))
        .unwrap();
        let mut doc = RegistryDoc::new("dev-a");
        doc.upsert_chat(&chat).unwrap();
        doc
    }

    #[test]
    fn a_goal_round_trips_and_a_pause_clears_nothing_it_shouldnt() {
        let mut doc = doc_with_chat("c");
        let now = Utc::now();
        let mut goal = SessionGoal::new("c", "ship it", None, None, now);
        doc.put_goal(&goal).unwrap();
        assert_eq!(doc.goal("c"), Some(goal.clone()));
        assert_eq!(doc.goals(), [goal.clone()]);

        goal.turns_used = 3;
        goal.summary = Some("half way".into());
        goal.pause(GoalPause::Blocked, now);
        doc.put_goal(&goal).unwrap();
        assert_eq!(doc.goal("c").unwrap().reason, Some(GoalPause::Blocked));

        goal.resume(now);
        doc.put_goal(&goal).unwrap();
        let read = doc.goal("c").unwrap();
        assert_eq!(read.status, GoalStatus::Active);
        assert_eq!(
            (read.reason, read.summary.as_deref(), read.ended_at),
            (None, None, None)
        );
        assert_eq!(read, goal);
    }

    #[test]
    fn clearing_removes_it_and_a_gone_session_has_none() {
        let mut doc = doc_with_chat("c");
        let goal = SessionGoal::new("c", "x", None, None, Utc::now());
        doc.put_goal(&goal).unwrap();
        doc.clear_goal("c");
        assert_eq!(doc.goal("c"), None);
        assert!(doc.goals().is_empty());

        assert!(
            doc.put_goal(&SessionGoal::new("gone", "x", None, None, Utc::now()))
                .is_err()
        );
        assert!(
            doc.put_goal(&SessionGoal::new("bad id", "x", None, None, Utc::now()))
                .is_err()
        );
        doc.clear_goal("never-had-one");
    }

    #[test]
    fn goals_dont_show_up_as_other_preferences() {
        let mut doc = doc_with_chat("c");
        doc.put_goal(&SessionGoal::new("c", "x", None, None, Utc::now()))
            .unwrap();
        assert!(doc.limit_resume_preferences().sessions.is_empty());
    }
}
