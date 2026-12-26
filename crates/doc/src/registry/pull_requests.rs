//! Pull requests attached to sessions (docs/design/inbox.md) in `preferences`
//! rows: `pr:<chatId>:<owner>/<name>/<number>`, one per link, so a device
//! unlinking and the host refreshing the same session can't overwrite each other.

use super::*;
use halterio_proto::ChangeRequestSummary;
use halterio_proto::session_pull_requests::{
    PULL_REQUEST_PREFIX, PullRequestLinkSource, PullRequestRef, SessionPullRequest,
    pull_request_ref,
};

fn source_key(source: PullRequestLinkSource) -> &'static str {
    match source {
        PullRequestLinkSource::Manual => "manual",
        PullRequestLinkSource::Created => "created",
        PullRequestLinkSource::Agent => "agent",
        PullRequestLinkSource::Dismissed => "dismissed",
    }
}

fn source_from(key: &str) -> Option<PullRequestLinkSource> {
    Some(match key {
        "manual" => PullRequestLinkSource::Manual,
        "created" => PullRequestLinkSource::Created,
        "agent" => PullRequestLinkSource::Agent,
        "dismissed" => PullRequestLinkSource::Dismissed,
        _ => return None,
    })
}

fn row_id(chat_id: &str, parsed: &PullRequestRef) -> Result<String, DocError> {
    let id = format!("{PULL_REQUEST_PREFIX}{chat_id}:{}", parsed.row_key());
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

impl RegistryDoc {
    /// Every link of every session that still exists, dismissed ones included.
    pub fn session_pull_requests(&self) -> Vec<SessionPullRequest> {
        let mut links: Vec<SessionPullRequest> = self
            .overlay_rows(KIND_PREFERENCES)
            .into_iter()
            .filter(|row| row.id.starts_with(PULL_REQUEST_PREFIX))
            .filter_map(|row| {
                let session_id = row.fields.get("chatId")?.as_str()?.to_owned();
                self.row_exists(KIND_CHATS, &session_id).then_some(())?;
                Some(SessionPullRequest {
                    session_id,
                    url: row.fields.get("url")?.as_str()?.to_owned(),
                    source: source_from(row.fields.get("source")?.as_str()?)?,
                    linked_at_ms: row.fields.get("linkedAt")?.as_i64()?,
                    summary: row
                        .fields
                        .get("summary")
                        .and_then(|value| serde_json::from_value(value.clone()).ok()),
                })
            })
            .collect();
        links.sort_by(|a, b| {
            (&a.session_id, a.linked_at_ms, &a.url).cmp(&(&b.session_id, b.linked_at_ms, &b.url))
        });
        links
    }

    fn pull_request_source(&self, id: &str) -> Option<PullRequestLinkSource> {
        let row = self.overlay_row(KIND_PREFERENCES, id)?;
        source_from(row.fields.get("source")?.as_str()?)
    }

    /// Attach `url` to `chat_id`. True when that changed anything. A link made
    /// from a `gh pr create` doesn't bring back one the person dismissed;
    /// linking it on purpose does.
    pub fn link_pull_request(
        &mut self,
        chat_id: &str,
        url: &str,
        source: PullRequestLinkSource,
        now_ms: i64,
    ) -> Result<bool, DocError> {
        let parsed = pull_request_ref(url)
            .ok_or_else(|| DocError::Schema("Not a GitHub pull request URL".into()))?;
        let id = row_id(chat_id, &parsed)?;
        if !self.row_exists(KIND_CHATS, chat_id) {
            return Err(DocError::Schema("Session no longer exists".into()));
        }
        match self.pull_request_source(&id) {
            Some(PullRequestLinkSource::Dismissed)
                if source == PullRequestLinkSource::Created =>
            {
                return Ok(false);
            }
            Some(PullRequestLinkSource::Dismissed) | None => {}
            Some(_) => return Ok(false),
        }
        self.write(
            KIND_PREFERENCES,
            &id,
            OpKind::Upsert,
            fields([
                ("chatId", json!(chat_id)),
                ("url", json!(parsed.url)),
                ("source", json!(source_key(source))),
                ("linkedAt", json!(now_ms)),
            ]),
        );
        Ok(true)
    }

    /// Detach `url` from `chat_id`. False when it wasn't linked.
    pub fn unlink_pull_request(&mut self, chat_id: &str, url: &str) -> Result<bool, DocError> {
        let parsed = pull_request_ref(url)
            .ok_or_else(|| DocError::Schema("Not a GitHub pull request URL".into()))?;
        let id = row_id(chat_id, &parsed)?;
        match self.pull_request_source(&id) {
            None | Some(PullRequestLinkSource::Dismissed) => Ok(false),
            Some(_) => {
                self.write(
                    KIND_PREFERENCES,
                    &id,
                    OpKind::Upsert,
                    fields([("source", json!(source_key(PullRequestLinkSource::Dismissed)))]),
                );
                Ok(true)
            }
        }
    }

    /// Save the latest read of a linked pull request.
    pub fn set_pull_request_summary(
        &mut self,
        chat_id: &str,
        url: &str,
        summary: &ChangeRequestSummary,
    ) -> Result<(), DocError> {
        let parsed = pull_request_ref(url)
            .ok_or_else(|| DocError::Schema("Not a GitHub pull request URL".into()))?;
        let id = row_id(chat_id, &parsed)?;
        if self.overlay_row(KIND_PREFERENCES, &id).is_none() {
            return Ok(());
        }
        self.write(
            KIND_PREFERENCES,
            &id,
            OpKind::Upsert,
            fields([("summary", json!(summary))]),
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn sources(doc: &RegistryDoc) -> Vec<PullRequestLinkSource> {
        doc.session_pull_requests().iter().map(|link| link.source).collect()
    }

    #[test]
    fn a_link_is_kept_once_and_spelled_canonically() {
        let mut doc = doc_with_chat("c");
        let created = PullRequestLinkSource::Created;
        assert!(doc.link_pull_request("c", "https://github.com/acme/app/pull/12/files", created, 5).unwrap());
        assert!(!doc.link_pull_request("c", URL, PullRequestLinkSource::Agent, 6).unwrap());
        assert!(!doc.link_pull_request("c", "https://github.com/ACME/app/pull/12", created, 7).unwrap());
        let links = doc.session_pull_requests();
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].url, URL);
        assert_eq!(links[0].session_id, "c");
        assert_eq!(links[0].source, created);
        assert_eq!(links[0].linked_at_ms, 5);
    }

    #[test]
    fn a_dismissed_link_stays_gone_until_someone_means_it() {
        let mut doc = doc_with_chat("c");
        doc.link_pull_request("c", URL, PullRequestLinkSource::Created, 1).unwrap();
        assert!(doc.unlink_pull_request("c", URL).unwrap());
        assert!(!doc.unlink_pull_request("c", URL).unwrap());
        assert_eq!(sources(&doc), [PullRequestLinkSource::Dismissed]);
        // Seeing the same `gh pr create` again changes nothing.
        assert!(!doc.link_pull_request("c", URL, PullRequestLinkSource::Created, 2).unwrap());
        assert_eq!(sources(&doc), [PullRequestLinkSource::Dismissed]);
        assert!(doc.link_pull_request("c", URL, PullRequestLinkSource::Manual, 3).unwrap());
        assert_eq!(sources(&doc), [PullRequestLinkSource::Manual]);
    }

    #[test]
    fn a_read_lands_on_the_link_and_survives_an_unlink_race() {
        let mut doc = doc_with_chat("c");
        doc.link_pull_request("c", URL, PullRequestLinkSource::Created, 1).unwrap();
        let summary = ChangeRequestSummary {
            provider: "github".into(),
            number: 12,
            title: "Fix".into(),
            url: URL.into(),
            state: halterio_proto::ChangeRequestState::Merged,
            base_ref: "main".into(),
            head_ref: "fix".into(),
        };
        doc.set_pull_request_summary("c", URL, &summary).unwrap();
        assert_eq!(doc.session_pull_requests()[0].summary.as_ref(), Some(&summary));
        // The sweep's write doesn't undo an unlink it raced with.
        doc.unlink_pull_request("c", URL).unwrap();
        doc.set_pull_request_summary("c", URL, &summary).unwrap();
        assert_eq!(sources(&doc), [PullRequestLinkSource::Dismissed]);
        // A pull request nobody linked doesn't appear from a stray read.
        doc.set_pull_request_summary("c", "https://github.com/acme/app/pull/13", &summary).unwrap();
        assert_eq!(doc.session_pull_requests().len(), 1);
    }

    #[test]
    fn only_real_sessions_and_pull_request_urls_are_linked() {
        let mut doc = doc_with_chat("c");
        let manual = PullRequestLinkSource::Manual;
        assert!(doc.link_pull_request("gone", URL, manual, 1).is_err());
        assert!(doc.link_pull_request("c", "https://github.com/acme/app/issues/1", manual, 1).is_err());
        assert!(doc.link_pull_request("", URL, manual, 1).is_err());
        assert!(doc.session_pull_requests().is_empty());
    }
}
