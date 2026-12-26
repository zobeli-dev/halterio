//! The NEW divider (IM15, docs/design/inbox.md): opening a session with
//! activity you haven't seen draws a "New" line before the first entry that
//! arrived after you last saw it, and opens the transcript where the new part
//! starts.
//!
//! - **When you last saw it.** The chat row's synced `last_seen_at`, read by
//!   [`UnreadMarker::arm`] as the session is selected, before selecting stamps
//!   it seen. A session you're watching live is stamped as output arrives, so
//!   it never gets a divider, and the next visit has none either.
//! - **Which entry.** The first whose arrival (start plus its duration, so a
//!   reply that was still running when you left counts) is after that time,
//!   with [`SEEN_GRACE_MS`] for clocks that disagree. Resolved once, from the
//!   first full transcript after selecting (a cached copy can be older), and
//!   then fixed while the session stays open: entries arriving while you read
//!   don't move it.
//! - **Where it opens.** One finished turn: at its final answer, after the
//!   turn's tool calls. Anything else: at the divider. The list clamps a target
//!   whose rows don't fill the view, so when everything new fits it opens at
//!   the bottom as before.

use gpui::{AnyElement, SharedString, div, prelude::*, px};
use halterio_doc::{MessageRole, MessageStatus, SessionMessageEntry};
use halterio_proto::{Chat, Session};

use crate::theme::Theme;
use crate::transcript::{Row, RowKind};

/// How much later than the seen time an entry must arrive to count as new.
/// The seen time is stamped by the device you read on, entry times by the
/// session's host; a little slack keeps a skewed clock from marking what you
/// already read as new.
pub(crate) const SEEN_GRACE_MS: i64 = 2_000;

/// A session opened with unseen activity, waiting for its transcript.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UnreadMarker {
    pub chat_id: String,
    /// The previous `last_seen_at`, epoch ms.
    pub since_ms: i64,
    /// `AppState::transcript_resets` when the session was selected: the
    /// marker resolves against the first full transcript after it.
    pub resets_at: u64,
}

impl UnreadMarker {
    /// A marker for `chat` when it has activity you haven't seen. A session
    /// that was never seen anywhere has no time to measure from and gets
    /// none: it opens at the bottom, as before.
    pub(crate) fn arm(chat: &Chat, session: Option<&Session>, resets: u64) -> Option<Self> {
        if !halterio_proto::view::has_unseen_activity(chat, session) {
            return None;
        }
        Some(Self {
            chat_id: chat.id.clone(),
            since_ms: chat.last_seen_at?.timestamp_millis(),
            resets_at: resets,
        })
    }
}

impl crate::state::AppState {
    /// Fixture hook: treat the open session as last seen at `since_ms`, as
    /// selecting it would when it has unseen activity. The next full
    /// transcript resolves the divider.
    pub fn fixture_unread_since(&mut self, chat_id: &str, since_ms: i64) {
        self.unread_marker = Some(UnreadMarker {
            chat_id: chat_id.to_owned(),
            since_ms,
            resets_at: self.transcript_resets,
        });
    }
}

/// Where a session with new entries opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Opening {
    /// The new part is one finished turn: start at its final answer.
    FinalAnswer { entry_id: String },
    /// Start at the divider.
    Divider,
}

/// The divider for one open session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Divider {
    /// The first new entry; the divider sits above its first row.
    pub entry_id: SharedString,
    pub opening: Opening,
}

fn arrival_ms(entry: &SessionMessageEntry) -> i64 {
    entry
        .created_at
        .saturating_add(entry.duration_ms.unwrap_or(0).max(0))
}

/// The index of the first entry that arrived after `since_ms`.
pub(crate) fn first_new_entry(entries: &[SessionMessageEntry], since_ms: i64) -> Option<usize> {
    let since = since_ms.saturating_add(SEEN_GRACE_MS);
    entries.iter().position(|entry| arrival_ms(entry) > since)
}

/// Where to open, given the new entries (`entries[first_new..]`): one
/// finished turn opens at its final answer, anything else at the divider.
pub(crate) fn opening(entries: &[SessionMessageEntry], first_new: usize) -> Opening {
    let new: Vec<&SessionMessageEntry> = entries[first_new.min(entries.len())..]
        .iter()
        .filter(|entry| entry.role != MessageRole::System)
        .collect();
    // A user message after the first new entry starts a second turn.
    let one_turn = new
        .iter()
        .skip(1)
        .all(|entry| entry.role != MessageRole::User);
    match new.last() {
        Some(last)
            if one_turn
                && last.role == MessageRole::Assistant
                && last.status != Some(MessageStatus::Streaming) =>
        {
            Opening::FinalAnswer {
                entry_id: last.id.clone(),
            }
        }
        _ => Opening::Divider,
    }
}

/// The divider for `entries`, seen last at `since_ms`; `None` when nothing
/// arrived since.
pub(crate) fn resolve(entries: &[SessionMessageEntry], since_ms: i64) -> Option<Divider> {
    let first = first_new_entry(entries, since_ms)?;
    Some(Divider {
        entry_id: entries[first].id.clone().into(),
        opening: opening(entries, first),
    })
}

/// Where the divider's entry starts in `rows`.
pub(crate) fn divider_row(rows: &[Row], divider: &Divider) -> Option<usize> {
    rows.iter().position(|row| row.entry_id == divider.entry_id)
}

/// The row to open at: the first row of the final answer (after the
/// entry's last tool group), or the divider's row. `None` until the rows
/// are there.
pub(crate) fn target_row(rows: &[Row], divider: &Divider) -> Option<usize> {
    let at_divider = divider_row(rows, divider)?;
    let Opening::FinalAnswer { entry_id } = &divider.opening else {
        return Some(at_divider);
    };
    let entry_rows: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| row.entry_id.as_ref() == entry_id.as_str())
        .map(|(ix, _)| ix)
        .collect();
    let Some(&first) = entry_rows.first() else {
        return Some(at_divider);
    };
    let is_work =
        |row: &Row| matches!(row.kind, RowKind::ToolGroup { .. }) || row.compact_fold.is_some();
    let answer = match entry_rows.iter().rposition(|&ix| is_work(&rows[ix])) {
        // The answer follows the turn's last tool calls; a turn that ends on
        // a tool call has no answer to start at.
        Some(last_work) => entry_rows.get(last_work + 1).copied(),
        None => Some(first),
    };
    Some(answer.unwrap_or(at_divider).max(at_divider))
}

/// What the open transcript keeps about its divider.
#[derive(Default)]
pub(crate) struct TranscriptDivider {
    /// Resolved for this session (with or without a divider).
    pub resolved: bool,
    pub divider: Option<Divider>,
    /// The opening scroll was issued.
    pub placed: bool,
    /// The opening scroll's first layout hasn't been checked yet: if the
    /// list clamped it to the bottom, the transcript follows its tail again.
    pub landing: bool,
}

impl TranscriptDivider {
    /// Whether `row` is the one the divider sits above.
    pub(crate) fn is_above(&self, rows: &[Row], ix: usize) -> bool {
        let Some(divider) = &self.divider else {
            return false;
        };
        rows.get(ix)
            .is_some_and(|row| row.entry_id == divider.entry_id)
            && ix
                .checked_sub(1)
                .and_then(|prev| rows.get(prev))
                .is_none_or(|prev| prev.entry_id != divider.entry_id)
    }
}

/// The divider's height, so the opening scroll can leave it in view under
/// the titlebar.
pub(crate) const DIVIDER_HEIGHT: f32 = 28.0;

/// The line itself: an accent rule with "New" at its end.
pub(crate) fn divider(theme: &Theme) -> AnyElement {
    let color = theme.accent;
    div()
        .debug_selector(|| "transcript-new-divider".into())
        .w_full()
        .h(px(DIVIDER_HEIGHT))
        .mb(px(Theme::SPACE_SM))
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(div().flex_1().h(px(1.0)).bg(color.opacity(0.7)))
        .child(
            div()
                .flex_none()
                .text_size(crate::typography::ui_rems(11.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(color)
                .child(SharedString::from("New")),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_doc::MessagePart;

    fn entry(id: &str, role: MessageRole, at: i64, duration: Option<i64>) -> SessionMessageEntry {
        SessionMessageEntry {
            id: id.into(),
            role,
            parts: vec![MessagePart::Text {
                id: format!("{id}-t"),
                text: "text".into(),
            }],
            created_at: at,
            device_id: "mac".into(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: duration,
        }
    }

    fn user(id: &str, at: i64) -> SessionMessageEntry {
        entry(id, MessageRole::User, at, None)
    }

    fn reply(id: &str, at: i64, duration: i64) -> SessionMessageEntry {
        entry(id, MessageRole::Assistant, at, Some(duration))
    }

    const SEEN: i64 = 100_000;

    #[test]
    fn nothing_new_means_no_divider() {
        let entries = [user("u1", 10_000), reply("a1", 11_000, 5_000)];
        assert_eq!(resolve(&entries, SEEN), None);
        assert_eq!(resolve(&[], SEEN), None);
        // Within the grace a skewed clock allows, it's still what you read.
        let entries = [user("u1", SEEN + SEEN_GRACE_MS - 1)];
        assert_eq!(resolve(&entries, SEEN), None);
    }

    #[test]
    fn one_new_turn_opens_at_its_final_answer() {
        let entries = [
            user("u1", 10_000),
            reply("a1", 11_000, 5_000),
            user("u2", SEEN + 10_000),
            reply("a2", SEEN + 11_000, 30_000),
        ];
        assert_eq!(
            resolve(&entries, SEEN),
            Some(Divider {
                entry_id: "u2".into(),
                opening: Opening::FinalAnswer {
                    entry_id: "a2".into()
                },
            })
        );
    }

    #[test]
    fn a_reply_that_finished_after_you_left_is_new() {
        // You sent u2 and watched a2 start, then left; it finished later.
        let entries = [
            user("u2", SEEN - 20_000),
            reply("a2", SEEN - 19_000, 60_000),
        ];
        let divider = resolve(&entries, SEEN).unwrap();
        assert_eq!(divider.entry_id.as_ref(), "a2");
        assert_eq!(
            divider.opening,
            Opening::FinalAnswer {
                entry_id: "a2".into()
            }
        );
    }

    #[test]
    fn several_new_turns_open_at_the_divider() {
        let entries = [
            user("u1", 10_000),
            reply("a1", 11_000, 5_000),
            user("u2", SEEN + 10_000),
            reply("a2", SEEN + 11_000, 5_000),
            user("u3", SEEN + 20_000),
            reply("a3", SEEN + 21_000, 5_000),
        ];
        let divider = resolve(&entries, SEEN).unwrap();
        assert_eq!(divider.entry_id.as_ref(), "u2");
        assert_eq!(divider.opening, Opening::Divider);
    }

    #[test]
    fn a_turn_still_running_or_waiting_opens_at_the_divider() {
        let mut running = reply("a2", SEEN + 11_000, 0);
        running.status = Some(MessageStatus::Streaming);
        running.duration_ms = None;
        let entries = [user("u2", SEEN + 10_000), running];
        assert_eq!(resolve(&entries, SEEN).unwrap().opening, Opening::Divider);
        // A queued prompt nothing has answered yet.
        let entries = [reply("a1", 11_000, 5_000), user("u2", SEEN + 10_000)];
        assert_eq!(resolve(&entries, SEEN).unwrap().opening, Opening::Divider);
    }

    #[test]
    fn entries_arriving_while_open_keep_the_divider_where_it_was() {
        let mut entries = vec![
            user("u1", 10_000),
            user("u2", SEEN + 10_000),
            reply("a2", SEEN + 11_000, 5_000),
        ];
        let at_open = resolve(&entries, SEEN).unwrap();
        // Resolution happens once; later entries come after the first new one,
        // so resolving again (as a check) names the same entry.
        entries.push(user("u3", SEEN + 50_000));
        entries.push(reply("a3", SEEN + 51_000, 5_000));
        assert_eq!(resolve(&entries, SEEN).unwrap().entry_id, at_open.entry_id);
    }

    fn row(id: &str, entry_id: &str, kind: RowKind) -> Row {
        Row {
            id: id.to_owned().into(),
            version: 0,
            turn_start: false,
            kind,
            entry_id: entry_id.to_owned().into(),
            timestamp: None,
            copy_text: None,
            compact_fold: None,
        }
    }

    fn chip(id: &str, entry_id: &str) -> Row {
        row(
            id,
            entry_id,
            RowKind::ErrorChip {
                message: "x".into(),
            },
        )
    }

    fn tools(id: &str, entry_id: &str) -> Row {
        row(
            id,
            entry_id,
            RowKind::ToolGroup {
                summary: "Ran 3 commands".into(),
                tools: Default::default(),
                auto_open: false,
                worked_secs: None,
                compact_shell: false,
            },
        )
    }

    #[test]
    fn the_final_answer_starts_after_the_last_tool_calls() {
        let rows = [
            chip("u1", "u1"),
            chip("u2", "u2"),
            chip("a2.0", "a2"),
            tools("a2.1", "a2"),
            chip("a2.2", "a2"),
            tools("a2.3", "a2"),
            chip("a2.4", "a2"),
            chip("a2.5", "a2"),
        ];
        let divider = Divider {
            entry_id: "u2".into(),
            opening: Opening::FinalAnswer {
                entry_id: "a2".into(),
            },
        };
        assert_eq!(divider_row(&rows, &divider), Some(1));
        assert_eq!(target_row(&rows, &divider), Some(6));
        // At the divider instead.
        let at_divider = Divider {
            opening: Opening::Divider,
            ..divider.clone()
        };
        assert_eq!(target_row(&rows, &at_divider), Some(1));
        // A turn that ends on a tool call has no answer: the divider.
        assert_eq!(target_row(&rows[..6], &divider), Some(1));
        // A reply with no tool calls starts at its first row.
        let plain = [chip("u2", "u2"), chip("a2.0", "a2"), chip("a2.1", "a2")];
        assert_eq!(target_row(&plain, &divider), Some(1));
        // Rows not built yet: nothing to scroll to.
        assert_eq!(target_row(&rows[..1], &divider), None);
    }

    #[test]
    fn the_divider_sits_above_its_entrys_first_row_only() {
        let rows = [chip("u1", "u1"), chip("u2.0", "u2"), chip("u2.1", "u2")];
        let state = TranscriptDivider {
            resolved: true,
            divider: Some(Divider {
                entry_id: "u2".into(),
                opening: Opening::Divider,
            }),
            ..Default::default()
        };
        let above: Vec<bool> = (0..3).map(|ix| state.is_above(&rows, ix)).collect();
        assert_eq!(above, [false, true, false]);
        assert!(!TranscriptDivider::default().is_above(&rows, 1));
    }

    #[test]
    fn only_an_unseen_session_that_was_seen_before_is_armed() {
        let now = chrono::Utc::now();
        let mut chat: Chat = serde_json::from_value(serde_json::json!({
            "id": "c", "deviceId": "mac", "archived": false, "createdAt": now,
        }))
        .unwrap();
        chat.last_message_at = Some(now);
        // Never seen: no time to measure from.
        assert_eq!(UnreadMarker::arm(&chat, None, 3), None);
        chat.last_seen_at = Some(now - chrono::Duration::minutes(5));
        let marker = UnreadMarker::arm(&chat, None, 3).unwrap();
        assert_eq!(
            marker.since_ms,
            chat.last_seen_at.unwrap().timestamp_millis()
        );
        assert_eq!(marker.resets_at, 3);
        // Seen since the last message: nothing new.
        chat.last_seen_at = Some(now);
        assert_eq!(UnreadMarker::arm(&chat, None, 3), None);
    }

    #[gpui::test]
    fn selecting_reads_the_seen_time_before_stamping_it(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext as _;
        let state = cx.new(|_| crate::state::AppState::new());
        let now = chrono::Utc::now();
        let seen = now - chrono::Duration::minutes(5);
        state.update(cx, |s, cx| {
            let mut chat: Chat = serde_json::from_value(serde_json::json!({
                "id": "c", "deviceId": "mac", "archived": false, "createdAt": seen,
            }))
            .unwrap();
            chat.last_message_at = Some(now);
            chat.last_seen_at = Some(seen);
            s.chats = vec![chat];
            s.select_chat(Some("c".into()), cx);
            let marker = s.unread_marker.clone().expect("armed");
            assert_eq!(marker.since_ms, seen.timestamp_millis());
            assert!(s.chats[0].last_seen_at.unwrap() > seen, "then stamped seen");

            // Seen now: the next visit has no divider.
            s.select_chat(None, cx);
            s.select_chat(Some("c".into()), cx);
            assert_eq!(s.unread_marker, None);
        });
    }
}
