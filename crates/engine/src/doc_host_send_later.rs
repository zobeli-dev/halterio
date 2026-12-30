//! Send later (IM14, docs/design/send-later.md): the doc host's side.
//!
//! A scheduled message is a queue row with a time. The drain
//! ([`DocHost::drain_queue`]) skips it until then
//! ([`halterio_doc::next_sendable`]) and notes every time it looks what each
//! queue waits for; [`crate::send_later::run`] brings the host back to the
//! chat when that time comes, with or without a window, and after a restart.

use std::path::Path;
use std::sync::Arc;

use halterio_doc::QueuedMessage;

use super::{ChatDocHandle, DocHost};
use crate::EngineError;
use crate::send_later::Book;

impl DocHost {
    /// Engine assembly: open the book in `data_dir` and start coming back for
    /// due messages. Once; later calls do nothing.
    pub fn start_send_later(&self, data_dir: &Path) {
        let book = Book::open(data_dir);
        if self.inner.send_later.set(book.clone()).is_err() {
            return;
        }
        let host = self.clone();
        let shutdown = self.inner.shutdown.clone();
        self.spawn_worker(crate::send_later::run(
            book,
            move |chat_id| {
                let host = host.clone();
                Box::pin(async move { host.kick_send_later(&chat_id).await })
            },
            shutdown,
        ));
    }

    pub(super) fn send_later_book(&self) -> Option<&Arc<Book>> {
        self.inner.send_later.get()
    }

    /// The engine is going down: no scheduled message goes out now.
    pub(super) fn send_later_frozen(&self) -> bool {
        self.send_later_book().is_some_and(|book| book.frozen())
    }

    /// Keep the book up with what `handle`'s queue waits for. Host only:
    /// the drain calls it once it knows this device hosts the chat.
    pub(super) fn note_send_later(&self, handle: &ChatDocHandle) {
        let Some(book) = self.send_later_book() else {
            return;
        };
        match handle.doc.read_queue() {
            Ok(queue) => {
                book.note(&handle.chat_id, halterio_doc::earliest_send_at(&queue));
            }
            Err(error) => {
                tracing::warn!(chat = %handle.chat_id, %error, "send later: queue unreadable");
            }
        }
    }

    /// A message is due in `chat_id`: open the chat and drain its queue,
    /// which sends it if nothing is running and notes what still waits.
    async fn kick_send_later(&self, chat_id: &str) {
        let Some(book) = self.send_later_book() else {
            return;
        };
        // Gone, or now another device's: nothing to come back for. A chat
        // the registry doesn't know yet (still loading at boot) stays, and so
        // does one of this computer's other workspace.
        if self
            .workspace()
            .is_some_and(|workspace| workspace.chat_is_elsewhere(chat_id))
        {
            return;
        }
        match self.workspace().map(|workspace| workspace.chat(chat_id)) {
            Some(Ok(None)) => {
                book.forget(chat_id);
                return;
            }
            Some(Ok(Some(chat))) if chat.device_id != self.inner.config.device_id => {
                book.forget(chat_id);
                return;
            }
            _ => {}
        }
        let handle = match self.open(chat_id) {
            Ok(handle) => handle,
            Err(error) => {
                tracing::warn!(chat = %chat_id, %error, "send later: chat unavailable");
                book.forget(chat_id);
                return;
            }
        };
        self.drain_queue(&handle).await;
    }

    /// The drain took `item` to send it. When it was scheduled, it is the
    /// person's message going out with nobody there: an active goal pauses
    /// for it (IM3), as for any message the loop didn't send.
    pub(super) fn sending_scheduled(&self, handle: &ChatDocHandle, item: &QueuedMessage) {
        if item.send_at.is_none() {
            return;
        }
        tracing::info!(chat = %handle.chat_id, row = %item.id, "sending a scheduled message");
        self.note_send_later(handle);
        if let Some(workspace) = self.workspace() {
            crate::goals::pause_for_user_message(workspace, &handle.chat_id, chrono::Utc::now());
        }
    }

    /// Change when a queued message goes (`SetQueuedMessageTime`): a time
    /// makes it wait for it, `None` makes it an ordinary queued message.
    /// A local write, like retyping one; the host picks it up from the doc.
    /// `false` when the row is gone or the time is unchanged.
    pub fn set_queued_message_time(
        &self,
        chat_id: &str,
        id: &str,
        send_at: Option<i64>,
    ) -> Result<bool, EngineError> {
        let handle = self.open(chat_id)?;
        let changed = handle.doc.set_queued_send_at(id, send_at)?;
        if changed {
            handle.publish_queue();
            // The book follows at once, as for a new scheduled message.
            if self.is_host(chat_id) {
                self.note_send_later(&handle);
            }
        }
        Ok(changed)
    }
}
