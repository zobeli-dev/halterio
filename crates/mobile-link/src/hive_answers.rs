//! What a phone remembers of an answer the person tapped under a bug's
//! "Needs you" line (H10, docs/design/hive.md §6), so the chosen button
//! stays lit, the line says "Sent: …" and its buttons take no second tap
//! until the lead has had its turn with it. The desktop's rule
//! (`crates/ui/src/shell/hive/answer.rs`, `prune_answered`) and the web's
//! port (`apps/web/src/ui/hive/answered.ts`), shared by both phones:
//!
//! - an answer goes when its line leaves the bug's row;
//! - while it is on its way (no reply yet, or its queue row isn't a message
//!   of the bug's transcript yet) it stays, and the row's `needsAt` it last
//!   saw moves along;
//! - once its message is in the transcript (or the reply named no row), it
//!   goes when the row's `needsAt` differs from that one while the bug isn't
//!   working.
//!
//! Where the bug's transcript can't be seen (it isn't the open session), an
//! answer on its way is kept as it is.

use std::collections::HashSet;

/// Where a tapped answer is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum HiveAnswerState {
    /// `QueueMessage` hasn't answered yet.
    Sending,
    /// Queued as the queue row `HiveAnswer::row`, and not in the bug's
    /// transcript yet (the row's id becomes its message's id). It may wait
    /// behind other turns there, so neither the bug's status nor a rewrite
    /// of its list says anything about it yet.
    Queued,
    /// In the bug's transcript, or the host didn't say which row it is.
    Delivered,
}

/// One answer the person tapped, kept in memory while the app runs.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct HiveAnswer {
    /// The line's words as a key ([`hive_answer_key`]).
    pub line: String,
    /// The answer that was sent.
    pub choice: String,
    /// The row's `needsAt` (ms since the epoch) while the answer was still
    /// on its way: a rewrite after it, once the bug's turn is over, means
    /// the lead had the answer and kept the line.
    pub needs_at_ms: Option<i64>,
    pub at: HiveAnswerState,
    /// The queue row it went in as, while `Queued`.
    pub row: Option<String>,
}

/// A line's words as a key: case and spacing aside (desktop `answer.rs`
/// `key`).
#[uniffi::export]
pub fn hive_answer_key(text: String) -> String {
    key(&text)
}

fn key(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// A tap on `choice` under the line `text`, on its way. `needs_at_ms` is
/// the bug's row's `needsAt` now.
#[uniffi::export]
pub fn hive_answer_sending(text: String, choice: String, needs_at_ms: Option<i64>) -> HiveAnswer {
    HiveAnswer {
        line: key(&text),
        choice,
        needs_at_ms,
        at: HiveAnswerState::Sending,
        row: None,
    }
}

/// `answer` once `QueueMessage` replied `reply_json` (`{"id": <row>}`): queued
/// as that row, or as good as delivered when the reply names none.
#[uniffi::export]
pub fn hive_answer_queued(answer: HiveAnswer, reply_json: String) -> HiveAnswer {
    let row = serde_json::from_str::<serde_json::Value>(&reply_json)
        .ok()
        .and_then(|reply| {
            reply
                .get("id")
                .and_then(|id| id.as_str())
                .map(str::to_owned)
        })
        .filter(|id| !id.is_empty());
    HiveAnswer {
        at: if row.is_some() {
            HiveAnswerState::Queued
        } else {
            HiveAnswerState::Delivered
        },
        row,
        ..answer
    }
}

/// A bug's answers after what its row and session say now: `lines` are the
/// row's "Needs you" lines (without their answers), `needs_at_ms` its
/// `needsAt`, `working` whether the bug is working, and `transcript_ids` the
/// ids of its transcript's messages when the phone shows that session (none
/// otherwise). The same list, in order, less what goes.
#[uniffi::export]
pub fn hive_prune_answers(
    answers: Vec<HiveAnswer>,
    lines: Vec<String>,
    needs_at_ms: Option<i64>,
    working: bool,
    transcript_ids: Option<Vec<String>>,
) -> Vec<HiveAnswer> {
    if answers.is_empty() {
        return answers;
    }
    let lines: HashSet<String> = lines.iter().map(|line| key(line)).collect();
    let transcript: Option<HashSet<String>> = transcript_ids.map(|ids| ids.into_iter().collect());
    answers
        .into_iter()
        .filter_map(|mut answer| {
            if !lines.contains(&key(&answer.line)) {
                return None;
            }
            if answer.at == HiveAnswerState::Queued
                && let (Some(row), Some(ids)) = (&answer.row, &transcript)
                && ids.contains(row)
            {
                answer.at = HiveAnswerState::Delivered;
                answer.row = None;
            }
            if answer.at != HiveAnswerState::Delivered {
                // Still on its way: whatever the lead does meanwhile isn't
                // its turn with this answer.
                if transcript.is_some() || answer.at == HiveAnswerState::Sending {
                    answer.needs_at_ms = needs_at_ms;
                }
                return Some(answer);
            }
            (working || answer.needs_at_ms == needs_at_ms).then_some(answer)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: &str = "Merge the checkout fix?";

    fn lines() -> Vec<String> {
        vec![LINE.to_owned(), "Something else".to_owned()]
    }

    fn ids(ids: &[&str]) -> Option<Vec<String>> {
        Some(ids.iter().map(|id| (*id).to_owned()).collect())
    }

    fn queued(needs_at: i64) -> HiveAnswer {
        hive_answer_queued(
            hive_answer_sending(LINE.into(), "Merge it".into(), Some(needs_at)),
            r#"{"id":"q1"}"#.into(),
        )
    }

    #[test]
    fn a_line_is_keyed_without_case_and_spacing() {
        assert_eq!(
            hive_answer_key("  Merge   the\tCheckout fix? ".into()),
            "merge the checkout fix?"
        );
        let sent = hive_answer_sending("MERGE the  checkout fix?".into(), "Merge it".into(), None);
        assert_eq!(sent.line, "merge the checkout fix?");
        assert_eq!(sent.at, HiveAnswerState::Sending);
        // Its line is still listed, in other spacing: kept.
        assert_eq!(
            hive_prune_answers(vec![sent.clone()], lines(), None, false, None),
            vec![sent]
        );
    }

    #[test]
    fn the_reply_says_which_row_it_is() {
        let sent = hive_answer_sending(LINE.into(), "Merge it".into(), Some(5));
        let answer = hive_answer_queued(sent.clone(), r#"{"id":"q1"}"#.into());
        assert_eq!(
            (answer.at, answer.row.as_deref()),
            (HiveAnswerState::Queued, Some("q1"))
        );
        // An older host that names no row: as good as delivered.
        for reply in ["{}", "null", "", r#"{"id":""}"#] {
            let answer = hive_answer_queued(sent.clone(), reply.into());
            assert_eq!(
                (answer.at, answer.row),
                (HiveAnswerState::Delivered, None),
                "{reply}"
            );
        }
    }

    #[test]
    fn an_answer_goes_with_its_line() {
        let answer = queued(5);
        assert!(
            hive_prune_answers(
                vec![answer],
                vec!["Something else".into()],
                Some(5),
                false,
                None
            )
            .is_empty()
        );
    }

    #[test]
    fn a_rewrite_after_the_bugs_turn_with_the_answer_brings_the_buttons_back() {
        // Queued at needsAt 5; the lead rewrites its list (6) while the
        // answer still waits in the queue: still on its way.
        let answer = queued(5);
        let kept = hive_prune_answers(vec![answer], lines(), Some(6), true, ids(&["m0"]));
        assert_eq!(
            (kept[0].at, kept[0].needs_at_ms),
            (HiveAnswerState::Queued, Some(6))
        );
        // Its message is in the transcript now, the bug is working on it.
        let kept = hive_prune_answers(kept, lines(), Some(6), true, ids(&["m0", "q1"]));
        assert_eq!(
            (kept[0].at, kept[0].needs_at_ms),
            (HiveAnswerState::Delivered, Some(6))
        );
        // Still working, the list rewritten: kept.
        let kept = hive_prune_answers(kept, lines(), Some(7), true, ids(&["m0", "q1"]));
        assert_eq!(kept.len(), 1);
        // Not working, no rewrite since: kept.
        let kept = hive_prune_answers(kept, lines(), Some(6), false, ids(&["m0", "q1"]));
        assert_eq!(kept.len(), 1);
        // The turn is over and the lead asked the same line again: the
        // buttons come back.
        assert!(hive_prune_answers(kept, lines(), Some(7), false, ids(&["m0", "q1"])).is_empty());
    }

    #[test]
    fn an_answer_on_its_way_is_kept_where_the_transcript_cant_be_seen() {
        let answer = queued(5);
        // The bug isn't the open session: the rewrite says nothing, and the
        // needsAt it saw stays.
        let kept = hive_prune_answers(vec![answer.clone()], lines(), Some(6), false, None);
        assert_eq!(kept, vec![answer]);
        // Opened later, with its message there and the row rewritten since:
        // the lead had its turn with it.
        assert!(hive_prune_answers(kept, lines(), Some(6), false, ids(&["q1"])).is_empty());
    }

    #[test]
    fn a_sending_answer_follows_the_row() {
        let sent = hive_answer_sending(LINE.into(), "Merge it".into(), Some(5));
        let kept = hive_prune_answers(vec![sent], lines(), Some(6), false, None);
        assert_eq!(
            (kept[0].at, kept[0].needs_at_ms),
            (HiveAnswerState::Sending, Some(6))
        );
    }

    #[test]
    fn a_delivered_answer_from_an_older_host_goes_on_the_next_rewrite() {
        let answer = hive_answer_queued(
            hive_answer_sending(LINE.into(), "Merge it".into(), Some(5)),
            "{}".into(),
        );
        assert_eq!(
            hive_prune_answers(vec![answer.clone()], lines(), Some(5), false, None).len(),
            1
        );
        assert!(hive_prune_answers(vec![answer], lines(), Some(6), false, None).is_empty());
    }
}
