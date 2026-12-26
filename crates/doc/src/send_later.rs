//! Send later (IM14, docs/design/send-later.md): a queued message that waits
//! for a time the person picked.
//!
//! It is an ordinary queue row ([`QueuedMessage`]) with a `sendAt` time, so
//! every device shows it in the session's queue and older ones show it as a
//! plain queued message. The chat's host holds it: the drain skips a row
//! whose time hasn't come, and once it has, the row waits its turn like any
//! other. Which row the drain may send next is [`next_sendable`].

use crate::queue::QueuedMessage;
use crate::schema::{DocError, SessionDoc};

/// The row's key on the doc (and in JSON).
pub const SEND_AT_KEY: &str = "sendAt";

impl QueuedMessage {
    /// Scheduled for later than `now_ms`: the drain leaves it where it is.
    pub fn waiting(&self, now_ms: i64) -> bool {
        self.send_at.is_some_and(|at| at > now_ms)
    }

    /// Scheduled, and its time has come.
    pub fn due(&self, now_ms: i64) -> bool {
        self.send_at.is_some_and(|at| at <= now_ms)
    }
}

/// The row the host's drain may send next, in queue order.
///
/// - A row still [`QueuedMessage::waiting`] is passed over: the rows behind
///   it go first.
/// - A due row waits its turn with the rest.
/// - `paused` (a Stop, a restart, a failed send) holds every row except a
///   due scheduled one: the person chose its time, and nobody may be there
///   to send the next message that would thaw the queue.
///
/// The caller still checks the row's delivery gate, the turn in flight and
/// the attachments, as it does for any row.
pub fn next_sendable(queue: &[QueuedMessage], paused: bool, now_ms: i64) -> Option<&QueuedMessage> {
    queue.iter().find(|row| {
        if paused {
            row.due(now_ms)
        } else {
            !row.waiting(now_ms)
        }
    })
}

/// The soonest time any row in `queue` is scheduled for, due or not: what
/// the host has to come back for.
pub fn earliest_send_at(queue: &[QueuedMessage]) -> Option<i64> {
    queue.iter().filter_map(|row| row.send_at).min()
}

impl SessionDoc {
    /// The drain's take: remove row `id` and hand it back only if it may
    /// still go out now, by [`next_sendable`]'s rule for one row, checked
    /// under the queue lock. A device can give the row a later time between
    /// the drain's read and its take; then it stays. `None` when it's gone
    /// or may not go.
    pub fn take_sendable(
        &self,
        id: &str,
        paused: bool,
        now_ms: i64,
    ) -> Result<Option<QueuedMessage>, DocError> {
        let _queue = self.lock_queue();
        let may_go = self.read_queue()?.into_iter().any(|row| {
            row.id == id
                && if paused {
                    row.due(now_ms)
                } else {
                    !row.waiting(now_ms)
                }
        });
        if !may_go {
            return Ok(None);
        }
        self.take_queued_locked(id)
    }

    /// Set or clear one row's send time. `None` makes it an ordinary queued
    /// message. `false` when the row is gone (sent, or removed elsewhere) or
    /// the time is unchanged.
    pub fn set_queued_send_at(&self, id: &str, send_at: Option<i64>) -> Result<bool, DocError> {
        let _queue = self.lock_queue();
        let queue = self.doc().get_movable_list("queue");
        let Some(index) = crate::queue::index_of(&queue, id) else {
            return Ok(false);
        };
        let Some(loro::ValueOrContainer::Container(loro::Container::Map(map))) = queue.get(index)
        else {
            return Ok(false);
        };
        let current = match map.get(SEND_AT_KEY) {
            Some(loro::ValueOrContainer::Value(loro::LoroValue::I64(at))) => Some(at),
            _ => None,
        };
        if current == send_at {
            return Ok(false);
        }
        match send_at {
            Some(at) => map.insert(SEND_AT_KEY, at)?,
            None => {
                map.delete(SEND_AT_KEY)?;
            }
        }
        self.doc().commit();
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, send_at: Option<i64>) -> QueuedMessage {
        let mut row = QueuedMessage::new(id, id, "device-a");
        row.send_at = send_at;
        row
    }

    fn ids(row: Option<&QueuedMessage>) -> Option<&str> {
        row.map(|row| row.id.as_str())
    }

    #[test]
    fn a_waiting_row_lets_the_rows_behind_it_go_first() {
        let queue = [row("later", Some(2_000)), row("plain", None)];
        assert_eq!(ids(next_sendable(&queue, false, 1_000)), Some("plain"));
        // Once due it is first again: it keeps its place in the queue.
        assert_eq!(ids(next_sendable(&queue, false, 2_000)), Some("later"));
    }

    #[test]
    fn a_due_row_waits_behind_the_rows_ahead_of_it() {
        let queue = [row("plain", None), row("due", Some(500))];
        assert_eq!(ids(next_sendable(&queue, false, 1_000)), Some("plain"));
    }

    #[test]
    fn a_pause_holds_everything_but_a_due_scheduled_row() {
        let queue = [
            row("plain", None),
            row("not yet", Some(5_000)),
            row("due", Some(900)),
        ];
        assert_eq!(ids(next_sendable(&queue, true, 1_000)), Some("due"));
        assert_eq!(ids(next_sendable(&queue, true, 800)), None);
        assert_eq!(ids(next_sendable(&[row("plain", None)], true, 0)), None);
    }

    #[test]
    fn nothing_to_send_while_every_row_waits() {
        let queue = [row("a", Some(3_000)), row("b", Some(2_000))];
        assert_eq!(next_sendable(&queue, false, 1_000), None);
        assert_eq!(earliest_send_at(&queue), Some(2_000));
        assert_eq!(earliest_send_at(&[row("plain", None)]), None);
    }

    #[test]
    fn the_time_round_trips_through_the_doc_and_can_be_changed_or_cleared() {
        let doc = SessionDoc::init("chat-1").unwrap();
        doc.push_queued(&row("q1", Some(1_700_000_000_000)))
            .unwrap();
        doc.push_queued(&row("q2", None)).unwrap();
        let read = doc.read_queue().unwrap();
        assert_eq!(read[0].send_at, Some(1_700_000_000_000));
        assert_eq!(read[1].send_at, None);

        assert!(
            doc.set_queued_send_at("q1", Some(1_800_000_000_000))
                .unwrap()
        );
        assert!(
            !doc.set_queued_send_at("q1", Some(1_800_000_000_000))
                .unwrap(),
            "unchanged"
        );
        assert_eq!(
            doc.read_queue().unwrap()[0].send_at,
            Some(1_800_000_000_000)
        );
        assert!(doc.set_queued_send_at("q2", Some(5)).unwrap());
        assert!(doc.set_queued_send_at("q1", None).unwrap());
        let read = doc.read_queue().unwrap();
        assert_eq!((read[0].send_at, read[1].send_at), (None, Some(5)));
        assert!(!doc.set_queued_send_at("gone", Some(1)).unwrap());
        // A text edit keeps the time.
        assert!(doc.set_queued_text("q2", "retyped", 10).unwrap());
        assert_eq!(doc.read_queue().unwrap()[1].send_at, Some(5));
    }

    /// The host's drain reads the queue without its lock, while a device may
    /// be appending a row. It must never see a scheduled row without its
    /// time: it would take it for an ordinary row and send it at once (the
    /// CI failure of `its_time_can_change_or_go_and_it_can_be_removed`).
    #[test]
    fn a_reader_never_sees_a_scheduled_row_without_its_time() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        let doc = Arc::new(SessionDoc::init("chat-1").unwrap());
        let done = Arc::new(AtomicBool::new(false));
        let reader = {
            let (doc, done) = (doc.clone(), done.clone());
            std::thread::spawn(move || {
                let mut seen = 0usize;
                while !done.load(Ordering::Acquire) {
                    for row in doc.read_queue().unwrap() {
                        assert!(
                            row.send_at.is_some(),
                            "a row showed up before its time: {row:?}"
                        );
                        seen += 1;
                    }
                }
                seen
            })
        };
        for n in 0..2_000 {
            let row = row(&format!("q{n}"), Some(4_000_000_000_000));
            if n % 2 == 0 {
                doc.push_queued(&row).unwrap();
            } else {
                doc.insert_queued(0, &row).unwrap();
            }
            if n % 50 == 49 {
                for id in (n - 49..=n).map(|n| format!("q{n}")) {
                    doc.take_queued(&id).unwrap();
                }
            }
        }
        done.store(true, Ordering::Release);
        assert!(reader.join().unwrap() > 0, "the reader looked at rows");
    }

    #[test]
    fn the_drain_takes_a_row_only_while_it_may_go() {
        let doc = SessionDoc::init("chat-1").unwrap();
        doc.push_queued(&row("plain", None)).unwrap();
        doc.push_queued(&row("later", Some(2_000))).unwrap();
        doc.push_queued(&row("due", Some(500))).unwrap();
        assert!(doc.take_sendable("later", false, 1_000).unwrap().is_none());
        assert!(
            doc.take_sendable("plain", true, 1_000).unwrap().is_none(),
            "paused"
        );
        assert!(doc.take_sendable("gone", false, 1_000).unwrap().is_none());
        assert_eq!(
            doc.take_sendable("due", true, 1_000)
                .unwrap()
                .map(|row| row.id),
            Some("due".into())
        );
        // Rescheduled between the drain's read and its take: it stays.
        assert!(doc.set_queued_send_at("plain", Some(9_000)).unwrap());
        assert!(doc.take_sendable("plain", false, 1_000).unwrap().is_none());
        assert_eq!(doc.read_queue().unwrap().len(), 2);
    }

    #[test]
    fn json_without_a_time_reads_as_an_ordinary_row() {
        let old: QueuedMessage = serde_json::from_value(serde_json::json!({
            "id": "q", "text": "hi", "issuedBy": "d", "issuedAt": 1
        }))
        .unwrap();
        assert_eq!(old.send_at, None);
        let mut new = old.clone();
        new.send_at = Some(42);
        assert_eq!(serde_json::to_value(&new).unwrap()["sendAt"], 42);
        assert!(serde_json::to_value(&old).unwrap().get("sendAt").is_none());
    }
}
