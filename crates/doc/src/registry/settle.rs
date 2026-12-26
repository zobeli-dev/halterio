//! Settling sessions on their own (docs/design/inbox.md, T3 and T4) in
//! `preferences` rows: `settle` holds the account's `onMerge` and `idleDays`,
//! and `settle:<chatId>` a session's own `onMerge`. One row per session because
//! field names can't carry an id (the edge allows letters and digits only),
//! like the Mesh switches. LWW, and any device may write them.

use super::*;
use halterio_proto::settle::{
    DEFAULT_IDLE_DAYS, IDLE_DAYS_CHOICES, SETTLE_PREFERENCES_ID, SETTLE_PREFIX, SessionSettle,
    SettlePreferences,
};

impl RegistryDoc {
    pub fn settle_preferences(&self) -> SettlePreferences {
        let account = self.overlay_row(KIND_PREFERENCES, SETTLE_PREFERENCES_ID);
        let field = |name| account.as_ref().and_then(|row| row.fields.get(name));
        let on_merge = field("onMerge").and_then(Value::as_bool).unwrap_or(true);
        let idle_days = field("idleDays")
            .and_then(Value::as_u64)
            .and_then(|days| u32::try_from(days).ok())
            .filter(|days| IDLE_DAYS_CHOICES.contains(days))
            .unwrap_or(DEFAULT_IDLE_DAYS);
        let mut sessions: Vec<SessionSettle> = self
            .overlay_rows(KIND_PREFERENCES)
            .into_iter()
            .filter_map(|row| {
                let id = row.id.strip_prefix(SETTLE_PREFIX)?;
                let on_merge = row.fields.get("onMerge").and_then(Value::as_bool)?;
                self.row_exists(KIND_CHATS, id).then(|| SessionSettle {
                    session_id: id.to_owned(),
                    on_merge,
                })
            })
            .collect();
        sessions.sort_by(|a, b| a.session_id.cmp(&b.session_id));
        SettlePreferences {
            on_merge,
            idle_days,
            sessions,
        }
    }

    /// "Settle a session when its pull request merges".
    pub fn set_settle_on_merge(&mut self, on: bool) {
        self.write(
            KIND_PREFERENCES,
            SETTLE_PREFERENCES_ID,
            OpKind::Upsert,
            fields([("onMerge", json!(on))]),
        );
    }

    /// "Settle idle sessions": one of [`IDLE_DAYS_CHOICES`], 0 for off.
    pub fn set_settle_idle_days(&mut self, days: u32) -> Result<(), DocError> {
        if !IDLE_DAYS_CHOICES.contains(&days) {
            return Err(DocError::Schema("Not an idle period we offer".into()));
        }
        self.write(
            KIND_PREFERENCES,
            SETTLE_PREFERENCES_ID,
            OpKind::Upsert,
            fields([("idleDays", json!(days))]),
        );
        Ok(())
    }

    /// `chat_id`'s own answer, whatever the account's is.
    pub fn set_chat_settle_on_merge(&mut self, chat_id: &str, on: bool) -> Result<(), DocError> {
        let id = format!("{SETTLE_PREFIX}{chat_id}");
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
            fields([("onMerge", json!(on))]),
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
        assert_eq!(doc.settle_preferences(), SettlePreferences::default());

        doc.set_settle_on_merge(false);
        doc.set_chat_settle_on_merge("c", true).unwrap();
        let preferences = doc.settle_preferences();
        assert!(!preferences.on_merge);
        assert_eq!(
            preferences.sessions,
            [SessionSettle {
                session_id: "c".into(),
                on_merge: true
            }]
        );

        let again = RegistryDoc::from_bytes(&doc.to_bytes().unwrap(), "dev-a").unwrap();
        assert_eq!(again.settle_preferences(), preferences);
    }

    #[test]
    fn the_idle_days_keep_the_merge_switch_and_refuse_what_we_dont_offer() {
        let mut doc = RegistryDoc::new("dev-a");
        doc.set_settle_on_merge(false);
        doc.set_settle_idle_days(7).unwrap();
        let again = RegistryDoc::from_bytes(&doc.to_bytes().unwrap(), "dev-a").unwrap();
        for preferences in [doc.settle_preferences(), again.settle_preferences()] {
            assert!(!preferences.on_merge);
            assert_eq!(preferences.idle_days, 7);
        }

        doc.set_settle_idle_days(0).unwrap();
        assert_eq!(doc.settle_preferences().idle_days, 0);
        assert!(doc.set_settle_idle_days(5).is_err());
        assert_eq!(doc.settle_preferences().idle_days, 0);
    }

    #[test]
    fn a_period_from_a_newer_device_reads_as_the_default() {
        let mut doc = RegistryDoc::new("dev-a");
        doc.write(
            KIND_PREFERENCES,
            SETTLE_PREFERENCES_ID,
            OpKind::Upsert,
            fields([("idleDays", json!(30))]),
        );
        assert_eq!(doc.settle_preferences().idle_days, DEFAULT_IDLE_DAYS);
    }

    #[test]
    fn only_real_sessions_get_a_switch() {
        let mut doc = doc_with_chat("c");
        assert!(doc.set_chat_settle_on_merge("gone", false).is_err());
        assert!(doc.set_chat_settle_on_merge("", false).is_err());
        assert!(doc.set_chat_settle_on_merge("bad id", false).is_err());
        assert!(doc.settle_preferences().sessions.is_empty());
    }

    #[test]
    fn a_deleted_sessions_switch_goes_with_it() {
        let mut doc = doc_with_chat("c");
        doc.set_chat_settle_on_merge("c", false).unwrap();
        doc.delete_chat("c").unwrap();
        assert!(doc.settle_preferences().sessions.is_empty());
    }
}
