//! "Fix failing checks" (docs/IMPROVEMENTS.md, IM4) in `preferences` rows:
//! `autoFixCi` holds the default for new pull requests (`on`, `since`), and
//! `autoFixCi:<chatId>:<owner>/<name>/<number>` one pull request's own switch
//! (`on`, `since`) next to the host's progress (`run`). The switch and the
//! progress are separate fields, so a device flipping the switch and the host
//! saving progress can't overwrite each other. LWW, and any device may write
//! the switches; only the host writes `run`.

use super::*;
use halterio_proto::auto_fix_ci::{
    AUTO_FIX_CI_PREFERENCES_ID, AUTO_FIX_CI_PREFIX, AutoFixCiPreferences, AutoFixRun,
    PullRequestAutoFix,
};
use halterio_proto::session_pull_requests::pull_request_ref;

impl RegistryDoc {
    pub fn auto_fix_ci_preferences(&self) -> AutoFixCiPreferences {
        let account = self.overlay_row(KIND_PREFERENCES, AUTO_FIX_CI_PREFERENCES_ID);
        let field = |name| account.as_ref().and_then(|row| row.fields.get(name));
        let on = field("on").and_then(Value::as_bool).unwrap_or(false);
        let on_since_ms = field("since").and_then(Value::as_i64).unwrap_or(0);
        let mut links: Vec<PullRequestAutoFix> = self
            .overlay_rows(KIND_PREFERENCES)
            .into_iter()
            .filter(|row| row.id.starts_with(AUTO_FIX_CI_PREFIX))
            .filter_map(|row| {
                let session_id = row.fields.get("chatId")?.as_str()?.to_owned();
                let url = row.fields.get("url")?.as_str()?.to_owned();
                self.row_exists(KIND_CHATS, &session_id).then_some(())?;
                Some(PullRequestAutoFix {
                    session_id,
                    url,
                    on: row.fields.get("on").and_then(Value::as_bool),
                    since_ms: row.fields.get("since").and_then(Value::as_i64).unwrap_or(0),
                    run: row
                        .fields
                        .get("run")
                        .and_then(|value| serde_json::from_value(value.clone()).ok()),
                })
            })
            .collect();
        links.sort_by(|a, b| (&a.session_id, &a.url).cmp(&(&b.session_id, &b.url)));
        AutoFixCiPreferences {
            on,
            on_since_ms,
            links,
        }
    }

    /// The default for pull requests linked from now on.
    pub fn set_auto_fix_ci(&mut self, on: bool, now_ms: i64) {
        let mut set = fields([("on", json!(on))]);
        if on {
            set.insert("since".into(), json!(now_ms));
        }
        self.write(
            KIND_PREFERENCES,
            AUTO_FIX_CI_PREFERENCES_ID,
            OpKind::Upsert,
            set,
        );
    }

    /// `url`'s own switch on `chat_id`. Turning it on, again or from paused,
    /// starts a new run: a fresh count.
    pub fn set_pull_request_auto_fix(
        &mut self,
        chat_id: &str,
        url: &str,
        on: bool,
        now_ms: i64,
    ) -> Result<(), DocError> {
        let (id, url) = self.auto_fix_row(chat_id, url)?;
        let mut set = fields([
            ("chatId", json!(chat_id)),
            ("url", json!(url)),
            ("on", json!(on)),
        ]);
        if on {
            set.insert("since".into(), json!(now_ms));
        }
        self.write(KIND_PREFERENCES, &id, OpKind::Upsert, set);
        Ok(())
    }

    /// The host's progress on `url` of `chat_id`.
    pub fn set_pull_request_auto_fix_run(
        &mut self,
        chat_id: &str,
        url: &str,
        run: &AutoFixRun,
    ) -> Result<(), DocError> {
        let (id, url) = self.auto_fix_row(chat_id, url)?;
        self.write(
            KIND_PREFERENCES,
            &id,
            OpKind::Upsert,
            fields([
                ("chatId", json!(chat_id)),
                ("url", json!(url)),
                ("run", json!(run)),
            ]),
        );
        Ok(())
    }

    fn auto_fix_row(&self, chat_id: &str, url: &str) -> Result<(String, String), DocError> {
        let parsed = pull_request_ref(url)
            .ok_or_else(|| DocError::Schema("Not a GitHub pull request URL".into()))?;
        let id = format!("{AUTO_FIX_CI_PREFIX}{chat_id}:{}", parsed.row_key());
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
        Ok((id, parsed.url))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::auto_fix_ci::{AutoFixPhase, PauseReason};

    const URL: &str = "https://github.com/acme/app/pull/12";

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

    fn paused() -> AutoFixRun {
        AutoFixRun {
            generation: 5,
            attempts: 3,
            asked_head: Some("a".repeat(40)),
            phase: AutoFixPhase::Paused {
                reason: PauseReason::OutOfAttempts,
                at_ms: 9,
            },
        }
    }

    #[test]
    fn off_by_default_and_a_round_trip_keeps_switch_and_run() {
        let mut doc = doc_with_chat("c");
        assert_eq!(
            doc.auto_fix_ci_preferences(),
            AutoFixCiPreferences::default()
        );

        doc.set_auto_fix_ci(true, 3);
        doc.set_pull_request_auto_fix("c", URL, true, 5).unwrap();
        doc.set_pull_request_auto_fix_run("c", URL, &paused())
            .unwrap();
        let preferences = doc.auto_fix_ci_preferences();
        assert!(preferences.on);
        assert_eq!(preferences.on_since_ms, 3);
        assert_eq!(
            preferences.links,
            [PullRequestAutoFix {
                session_id: "c".into(),
                url: URL.into(),
                on: Some(true),
                since_ms: 5,
                run: Some(paused()),
            }]
        );
        let again = RegistryDoc::from_bytes(&doc.to_bytes().unwrap(), "dev-a").unwrap();
        assert_eq!(again.auto_fix_ci_preferences(), preferences);
    }

    #[test]
    fn the_switch_and_the_run_dont_overwrite_each_other() {
        let mut doc = doc_with_chat("c");
        doc.set_pull_request_auto_fix_run("c", URL, &paused())
            .unwrap();
        // The host saved progress with no switch of its own: it follows the
        // default.
        assert_eq!(doc.auto_fix_ci_preferences().links[0].on, None);
        doc.set_pull_request_auto_fix("c", "https://github.com/Acme/App/pull/12/files", true, 8)
            .unwrap();
        let link = &doc.auto_fix_ci_preferences().links[0];
        assert_eq!((link.on, link.since_ms), (Some(true), 8));
        assert_eq!(link.run, Some(paused()));

        // Switching off keeps when it was last on.
        doc.set_pull_request_auto_fix("c", URL, false, 20).unwrap();
        let link = &doc.auto_fix_ci_preferences().links[0];
        assert_eq!((link.on, link.since_ms), (Some(false), 8));
        doc.set_auto_fix_ci(true, 25);
        doc.set_auto_fix_ci(false, 30);
        let preferences = doc.auto_fix_ci_preferences();
        assert_eq!((preferences.on, preferences.on_since_ms), (false, 25));
    }

    #[test]
    fn only_real_sessions_and_pull_requests_get_a_row() {
        let mut doc = doc_with_chat("c");
        assert!(doc.set_pull_request_auto_fix("gone", URL, true, 1).is_err());
        assert!(
            doc.set_pull_request_auto_fix("c", "https://example.com/x", true, 1)
                .is_err()
        );
        assert!(
            doc.set_pull_request_auto_fix("bad id", URL, true, 1)
                .is_err()
        );
        assert!(doc.auto_fix_ci_preferences().links.is_empty());

        doc.set_pull_request_auto_fix("c", URL, true, 1).unwrap();
        doc.delete_chat("c").unwrap();
        assert!(doc.auto_fix_ci_preferences().links.is_empty());
    }
}
