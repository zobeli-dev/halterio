//! The conversation as it goes to another computer (§7): without what acts
//! on the source or names something only the source has, and small enough for
//! one call on every route.

use halterio_doc::{MessagePart, MessageRole, SessionMessageEntry, SubagentStatus};
use halterio_proto::chat_continuation::{MAX_ENTRY_BYTES, MAX_HISTORY_BYTES};
use serde_json::Value;

/// Longest a text of an entry that is too big stays, tried in turn.
const CLIP_CHARS: [usize; 6] = [32 * 1024, 16 * 1024, 8 * 1024, 4 * 1024, 2 * 1024, 1024];

/// `entry` as another computer can hold it, `None` when nothing is left of
/// it. The target runs it again: it doesn't take the source's word.
pub fn portable(entry: SessionMessageEntry) -> Option<SessionMessageEntry> {
    let mut entry = crate::chat_fork::settled(entry);
    let had_parts = !entry.parts.is_empty();
    entry.parts.retain(|part| {
        !matches!(
            part,
            MessagePart::Dialog { .. }
                | MessagePart::DialogDone { .. }
                | MessagePart::HiveProposal { .. }
                | MessagePart::Waiting { .. }
        )
    });
    if entry.role == MessageRole::System && had_parts && entry.parts.is_empty() {
        return None;
    }
    for part in &mut entry.parts {
        if let MessagePart::Tool {
            output_ref,
            output_bytes,
            diff_ref,
            subagent_ref,
            subagent_status,
            ..
        } = part
        {
            // Blobs and docs under the source's session and account.
            *output_ref = None;
            *output_bytes = None;
            *diff_ref = None;
            *subagent_ref = None;
            if *subagent_status == Some(SubagentStatus::Running) {
                *subagent_status = Some(SubagentStatus::Done);
            }
        }
    }
    Some(entry)
}

/// What fits in one call, and how many messages didn't.
#[derive(Debug, Clone, PartialEq)]
pub struct History {
    pub entries: Vec<SessionMessageEntry>,
    pub omitted: u32,
}

/// The first message the person sent, then the newest entries that fit.
pub fn bounded(entries: Vec<SessionMessageEntry>) -> History {
    bounded_to(entries, MAX_HISTORY_BYTES, MAX_ENTRY_BYTES)
}

fn bounded_to(entries: Vec<SessionMessageEntry>, max: usize, max_entry: usize) -> History {
    let entries: Vec<(SessionMessageEntry, usize)> = entries
        .into_iter()
        .map(|entry| {
            let entry = clipped(entry, max_entry);
            // The comma after it.
            let bytes = json_len(&entry) + 1;
            (entry, bytes)
        })
        .collect();
    let first = entries
        .iter()
        .position(|(entry, _)| entry.role == MessageRole::User);
    // The array's brackets.
    let mut used = 2 + first.map_or(0, |ix| entries[ix].1);
    let mut start = entries.len();
    while start > 0 {
        let ix = start - 1;
        let bytes = if first == Some(ix) { 0 } else { entries[ix].1 };
        if used + bytes > max {
            break;
        }
        used += bytes;
        start = ix;
    }
    let mut omitted = 0;
    let mut kept: Vec<SessionMessageEntry> = Vec::with_capacity(entries.len() - start + 1);
    for (ix, (entry, _)) in entries.into_iter().enumerate() {
        if ix >= start || first == Some(ix) {
            kept.push(entry);
        } else if entry.role != MessageRole::System {
            omitted += 1;
        }
    }
    let ids: std::collections::HashSet<String> = kept.iter().map(|e| e.id.clone()).collect();
    for entry in &mut kept {
        if entry
            .continuation_of
            .as_ref()
            .is_some_and(|id| !ids.contains(id))
        {
            entry.continuation_of = None;
        }
    }
    History {
        entries: kept,
        omitted,
    }
}

pub(super) fn json_len(value: &impl serde::Serialize) -> usize {
    serde_json::to_vec(value).map_or(usize::MAX / 4, |bytes| bytes.len())
}

/// `entry`, when it is over `max`, with its long texts cut and, if that
/// isn't enough, without its oldest parts. A marker says so.
fn clipped(entry: SessionMessageEntry, max: usize) -> SessionMessageEntry {
    if json_len(&entry) <= max {
        return entry;
    }
    let mut smallest = None;
    for chars in CLIP_CHARS {
        let Some(short) = with_texts_cut(&entry, chars) else {
            break;
        };
        if json_len(&short) <= max {
            return short;
        }
        smallest = Some(short);
    }
    let mut entry = smallest.unwrap_or(entry);
    let marker = MessagePart::Text {
        id: format!("{}-cut", entry.id),
        text: "[Too long to copy: the start of this message is only in the original session.]"
            .into(),
    };
    let sizes: Vec<usize> = entry.parts.iter().map(|part| json_len(part) + 1).collect();
    let mut room = max
        .saturating_sub(json_len(&SessionMessageEntry {
            parts: vec![marker.clone()],
            ..entry.clone()
        }))
        .saturating_sub(1);
    let mut keep = sizes.len();
    while keep > 0 && sizes[keep - 1] <= room {
        keep -= 1;
        room -= sizes[keep];
    }
    entry.parts.drain(..keep);
    entry.parts.insert(0, marker);
    entry
}

/// `entry` with no text in its parts longer than `chars`.
fn with_texts_cut(entry: &SessionMessageEntry, chars: usize) -> Option<SessionMessageEntry> {
    let mut value = serde_json::to_value(entry).ok()?;
    cut_texts(value.get_mut("parts")?, chars);
    serde_json::from_value(value).ok()
}

fn cut_texts(value: &mut Value, chars: usize) {
    match value {
        Value::String(text) => {
            if let Some((at, _)) = text.char_indices().nth(chars) {
                let left = text[at..].chars().count();
                text.truncate(at);
                text.push_str(&format!(
                    "\n[Cut: {left} more characters are only in the original session.]"
                ));
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|item| cut_texts(item, chars)),
        Value::Object(fields) => fields.values_mut().for_each(|item| cut_texts(item, chars)),
        _ => {}
    }
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;
