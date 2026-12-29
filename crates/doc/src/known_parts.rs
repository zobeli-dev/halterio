//! Which part kinds a `WatchDocMessages` watcher can decode.
//!
//! Desktops up to v0.8.0 decode frames with a strict `MessagePart` enum: when
//! one watches a chat on a newer computer (Direct Link, a Cloud computer), an
//! unknown kind fails every frame and the watch retries for ever. So the host
//! sends the kinds added since only to a watcher that names them, and folds
//! the others to a text part with the same id: what an older build reading
//! the doc makes of them.

use serde_json::{Value, json};

/// The watch param naming the kinds: `{"knownParts": ["hiveProposal"]}`.
pub const KNOWN_PARTS_PARAM: &str = "knownParts";

/// Every kind a watcher has to name.
pub const KINDS: [&str; 3] = [
    crate::hive_proposal::KIND,
    crate::dialog::KIND,
    crate::dialog::DONE_KIND,
];

/// Ask for all of them: this build draws, or skips, each.
pub fn ask_for_all(params: &mut Value) {
    params[KNOWN_PARTS_PARAM] = json!(KINDS);
}

/// The kinds a watcher with `params` didn't name.
pub fn unknown_to(params: &Value) -> Vec<&'static str> {
    let named = params.get(KNOWN_PARTS_PARAM).and_then(Value::as_array);
    KINDS
        .into_iter()
        .filter(|kind| !named.is_some_and(|named| named.iter().any(|name| name == kind)))
        .collect()
}

/// Fold the parts of `kinds` in a serialized `TranscriptUpdate` (its `reset`
/// entries and its `upsert`s' entries).
pub fn fold(frame: &mut Value, kinds: &[&str]) {
    let fold_entry = |entry: &mut Value| {
        let Some(parts) = entry.get_mut("parts").and_then(Value::as_array_mut) else {
            return;
        };
        for part in parts {
            let kind = part.get("kind").and_then(Value::as_str).unwrap_or_default();
            if !kinds.contains(&kind) {
                continue;
            }
            let id = part.get("id").cloned().unwrap_or_default();
            let text = (kind == crate::dialog::KIND)
                .then(|| part.get("dialog").cloned())
                .flatten()
                .and_then(|raw| serde_json::from_value::<halterio_proto::dialogs::Dialog>(raw).ok())
                .map(|dialog| dialog.fallback_text())
                .unwrap_or_default();
            *part = json!({ "kind": "text", "id": id, "text": text });
        }
    };
    if let Some(entries) = frame.get_mut("reset").and_then(Value::as_array_mut) {
        entries.iter_mut().for_each(fold_entry);
    }
    if let Some(upserts) = frame.get_mut("upsert").and_then(Value::as_array_mut) {
        for upsert in upserts {
            if let Some(entry) = upsert.get_mut("entry") {
                fold_entry(entry);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_watcher_gets_only_the_kinds_it_named() {
        assert_eq!(unknown_to(&json!({ "chatId": "c" })), KINDS);
        assert_eq!(
            unknown_to(&json!({ "knownParts": ["hiveProposal"] })),
            ["dialog", "dialogDone"]
        );
        let mut all = json!({ "chatId": "c" });
        ask_for_all(&mut all);
        assert!(unknown_to(&all).is_empty());
    }

    /// The web app and an older desktop: a line that says where to answer.
    #[test]
    fn a_dialog_folds_to_a_line_and_its_end_to_nothing() {
        let mut frame = json!({ "reset": [{ "parts": [
            { "kind": "dialog", "id": "d1", "dialog": { "title": "Which name?", "blocks": [] } },
            { "kind": "dialogDone", "id": "d1:done", "dialogId": "d1", "outcome": "answered" },
            { "kind": "text", "id": "t", "text": "Hi" },
        ] }] });
        fold(&mut frame, &unknown_to(&json!({})));
        let parts = &frame["reset"][0]["parts"];
        assert_eq!(parts[0]["kind"], "text");
        assert_eq!(parts[0]["id"], "d1");
        assert!(parts[0]["text"].as_str().unwrap().contains("“Which name?”"));
        assert_eq!(
            parts[1],
            json!({ "kind": "text", "id": "d1:done", "text": "" })
        );
        assert_eq!(parts[2]["text"], "Hi");
    }
}
