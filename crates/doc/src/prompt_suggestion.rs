//! The session's suggested next prompt (docs/design/prompt-suggestions.md),
//! one atomic value in the doc's `meta`, as the context usage is. Only the
//! host writes it. Older readers ignore it.

use halterio_proto::prompt_suggestion::PromptSuggestion;
use loro::LoroValue;

use crate::{DocError, MessageRole, SessionDoc, SessionMessageEntry};

const KEY: &str = "promptSuggestion";

impl SessionDoc {
    pub fn prompt_suggestion(&self) -> Option<PromptSuggestion> {
        let loro::ValueOrContainer::Value(LoroValue::String(value)) =
            self.doc().get_map("meta").get(KEY)?
        else {
            return None;
        };
        serde_json::from_str(&value).ok()
    }

    pub fn set_prompt_suggestion(&self, suggestion: &PromptSuggestion) -> Result<(), DocError> {
        if self.prompt_suggestion().as_ref() != Some(suggestion) {
            self.doc()
                .get_map("meta")
                .insert(KEY, serde_json::to_string(suggestion)?)?;
            self.doc().commit();
        }
        Ok(())
    }
}

/// `suggestion`'s text while the reply it follows is still the last thing
/// said. Halterio's own entries (a wait, a side chat's result) don't count.
pub fn offered_suggestion<'a>(
    suggestion: Option<&'a PromptSuggestion>,
    entries: &[SessionMessageEntry],
) -> Option<&'a str> {
    let suggestion = suggestion?;
    let last = entries
        .iter()
        .rev()
        .find(|entry| entry.role != MessageRole::System)?;
    (last.id == suggestion.after).then_some(suggestion.text.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, role: MessageRole) -> SessionMessageEntry {
        SessionMessageEntry {
            id: id.into(),
            role,
            parts: Vec::new(),
            created_at: 0,
            device_id: "d".into(),
            status: None,
            continuation_of: None,
            duration_ms: None,
        }
    }

    #[test]
    fn a_suggestion_ends_with_the_next_message() {
        let suggestion = PromptSuggestion {
            after: "a1".into(),
            text: "go ahead".into(),
        };
        let mut entries = vec![
            entry("u1", MessageRole::User),
            entry("a1", MessageRole::Assistant),
        ];
        assert_eq!(
            offered_suggestion(Some(&suggestion), &entries),
            Some("go ahead")
        );
        entries.push(entry("w1", MessageRole::System));
        assert!(offered_suggestion(Some(&suggestion), &entries).is_some());
        entries.push(entry("u2", MessageRole::User));
        assert_eq!(offered_suggestion(Some(&suggestion), &entries), None);
        assert_eq!(offered_suggestion(Some(&suggestion), &[]), None);
        assert_eq!(offered_suggestion(None, &entries), None);
    }

    #[test]
    fn the_doc_carries_the_latest_to_a_replica() {
        let host = SessionDoc::init("chat").unwrap();
        assert_eq!(host.prompt_suggestion(), None);
        for (after, text) in [("a1", "yes"), ("a2", "run the tests")] {
            let suggestion = PromptSuggestion {
                after: after.into(),
                text: text.into(),
            };
            host.set_prompt_suggestion(&suggestion).unwrap();
            let replica = SessionDoc::from_doc(loro::LoroDoc::new());
            replica
                .doc()
                .import(&host.export_snapshot().unwrap())
                .unwrap();
            assert_eq!(replica.prompt_suggestion(), Some(suggestion));
        }
    }
}
