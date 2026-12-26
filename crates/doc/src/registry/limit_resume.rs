//! The "resume after usage limits" switches
//! (docs/design/quality-of-life.md, Q8) in `preferences` rows: `limitResume`
//! holds the account's, and `limitResume:<chatId>` a session's own answer. One
//! row per session because field names can't carry an id, as for settling. LWW,
//! and any device may write them.

use super::*;
use halterio_proto::limit_resume::{
    LIMIT_RESUME_PREFERENCES_ID, LIMIT_RESUME_PREFIX, LimitResumePreferences, SessionLimitResume,
};

impl RegistryDoc {
    pub fn limit_resume_preferences(&self) -> LimitResumePreferences {
        let on = self
            .overlay_row(KIND_PREFERENCES, LIMIT_RESUME_PREFERENCES_ID)
            .and_then(|row| row.fields.get("on").and_then(Value::as_bool))
            .unwrap_or(true);
        let mut sessions: Vec<SessionLimitResume> = self
            .overlay_rows(KIND_PREFERENCES)
            .into_iter()
            .filter_map(|row| {
                let id = row.id.strip_prefix(LIMIT_RESUME_PREFIX)?;
                let on = row.fields.get("on").and_then(Value::as_bool)?;
                self.row_exists(KIND_CHATS, id).then(|| SessionLimitResume {
                    session_id: id.to_owned(),
                    on,
                })
            })
            .collect();
        sessions.sort_by(|a, b| a.session_id.cmp(&b.session_id));
        LimitResumePreferences { on, sessions }
    }

    /// "Resume after usage limits".
    pub fn set_limit_resume(&mut self, on: bool) {
        self.write(
            KIND_PREFERENCES,
            LIMIT_RESUME_PREFERENCES_ID,
            OpKind::Upsert,
            fields([("on", json!(on))]),
        );
    }

    /// `chat_id`'s own answer, whatever the account's is.
    pub fn set_chat_limit_resume(&mut self, chat_id: &str, on: bool) -> Result<(), DocError> {
        let id = format!("{LIMIT_RESUME_PREFIX}{chat_id}");
        if chat_id.is_empty()
            || id.len() > 256
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.:@/-".contains(&b))
        {
            return Err(DocError::Schema("Invalid session ID".into()));
        }
        if !self.row_exists(KIND_CHATS, chat_id) {
            return Err(DocError::Schema("Session no longer exists".into()));
        }
        self.write(
            KIND_PREFERENCES,
            &id,
            OpKind::Upsert,
            fields([("on", json!(on))]),
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn the_switches_default_on_and_survive_a_round_trip() {
        let mut doc = doc_with_chat("c");
        assert_eq!(
            doc.limit_resume_preferences(),
            LimitResumePreferences::default()
        );

        doc.set_limit_resume(false);
        doc.set_chat_limit_resume("c", true).unwrap();
        let preferences = doc.limit_resume_preferences();
        assert!(!preferences.on);
        assert_eq!(
            preferences.sessions,
            [SessionLimitResume {
                session_id: "c".into(),
                on: true
            }]
        );

        let again = RegistryDoc::from_bytes(&doc.to_bytes().unwrap(), "dev-a").unwrap();
        assert_eq!(again.limit_resume_preferences(), preferences);
    }

    #[test]
    fn only_real_sessions_get_a_switch() {
        let mut doc = doc_with_chat("c");
        assert!(doc.set_chat_limit_resume("gone", false).is_err());
        assert!(doc.set_chat_limit_resume("", false).is_err());
        assert!(doc.set_chat_limit_resume("bad id", false).is_err());
        assert!(doc.limit_resume_preferences().sessions.is_empty());
    }

    #[test]
    fn a_deleted_sessions_switch_goes_with_it() {
        let mut doc = doc_with_chat("c");
        doc.set_chat_limit_resume("c", false).unwrap();
        doc.delete_chat("c").unwrap();
        assert!(doc.limit_resume_preferences().sessions.is_empty());
    }

    #[test]
    fn the_settle_rows_are_not_mistaken_for_these() {
        let mut doc = doc_with_chat("c");
        doc.set_chat_settle_on_merge("c", false).unwrap();
        assert!(doc.limit_resume_preferences().sessions.is_empty());
    }
}
