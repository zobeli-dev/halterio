//! A chat on disk: its last full snapshot (the base, in `snapshots`) and,
//! after it, what each save since then added (`snapshot_deltas`, an
//! append-only log of Loro updates). A save writes what changed instead of
//! the whole chat (DAN-121); once the log is large next to its base it is
//! folded into a new one.
//!
//! What holds, whatever crashes:
//! - Every save is one transaction: the content, the room cursor that goes
//!   with it and the change stamp of the message index land together.
//! - A log belongs to one base. A base has a random id
//!   (`snapshot_bases.base_id`), its log rows carry it, and rows of another
//!   base are never read or added. Whoever replaces or deletes a base takes
//!   its log along; triggers do that for a Halterio that has never heard of
//!   logs and opens the same database (see the migration in `store.rs`).
//! - The base's own columns in `snapshots` keep the cursor of the base's own
//!   content. An older Halterio reads only those: it sees an older chat, but
//!   never a cursor ahead of it, so a synced chat downloads the rest again.

use std::sync::Arc;

use loro::{ExportMode, LoroDoc, VersionVector};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

use crate::store::{DocsStore, StoreError, now_ms, store_blocking};

/// A log is folded once it holds half its base's bytes, so folding writes at
/// most about three times what the saves themselves did. Small chats wait
/// for this much instead of folding every few saves.
const MIN_FULL_BYTES: usize = 256 * 1024;
/// Opening a chat imports its log row by row, so many small rows cost more
/// than their bytes: this many saves in a row become one row, and a log of
/// `FULL_ROWS` rows is full whatever its size.
const SEGMENT_ROWS: usize = 64;
const FULL_ROWS: usize = 128;
/// A quiet chat folds a log with this fraction of a full one's bytes
/// ([`Fold::Quiet`]); a shorter one isn't worth a whole write.
const QUIET_FRACTION: usize = 4;

/// When a save folds the log into a new base.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fold {
    /// Only once the log is full: the chat is being written to.
    Full,
    /// Also a part-full one: the chat has gone quiet.
    Quiet,
    /// Any log at all: the chat is closing. After a clean quit the bases are
    /// complete, for an older Halterio too.
    Close,
}

/// The room cursor a save certifies, and the doc lineage it belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomCursor {
    pub cursor: u64,
    pub epoch: u32,
}

/// What one save recorded beside the content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stamp {
    pub(crate) cursor: u64,
    pub(crate) epoch: u32,
    pub(crate) verified: bool,
    pub(crate) saved_at: i64,
}

/// Where a chat's log ends: what the next save continues from. It comes only
/// from reading the stored chat ([`StoredDoc::open`]) or from a committed
/// save, so `vv` never claims content that isn't on disk.
#[derive(Clone, Debug)]
pub struct LogHead {
    base_id: i64,
    vv: VersionVector,
    base_bytes: usize,
    log_bytes: usize,
    rows: usize,
    last_row: i64,
    segment: Segment,
    stamp: Stamp,
}

/// The rows since the last one that stands for several saves.
#[derive(Clone, Debug)]
struct Segment {
    from: VersionVector,
    first_row: i64,
    rows: usize,
    bytes: usize,
}

impl Segment {
    fn new(from: VersionVector) -> Self {
        Self {
            from,
            first_row: 0,
            rows: 0,
            bytes: 0,
        }
    }
}

impl LogHead {
    /// Whether the log, with `adding` more bytes, is due.
    fn due(&self, adding: usize, fold: Fold) -> bool {
        let bytes = self.log_bytes + adding;
        let full = (self.base_bytes / 2).max(MIN_FULL_BYTES);
        match fold {
            Fold::Full => bytes >= full || self.rows >= FULL_ROWS,
            Fold::Quiet => bytes >= full / QUIET_FRACTION,
            Fold::Close => bytes > 0,
        }
    }
}

struct Row {
    id: i64,
    /// Empty when only the cursor moved.
    bytes: Vec<u8>,
    stamp: Stamp,
}

/// A stored chat as read from disk, not yet imported.
pub struct StoredDoc {
    doc_id: String,
    base: Vec<u8>,
    base_stamp: Stamp,
    rows: Vec<Row>,
    /// `None`: nothing may be appended after this base; the next save
    /// writes a new one.
    base_id: Option<i64>,
}

/// A stored chat, imported.
pub struct OpenedDoc {
    pub doc: LoroDoc,
    pub cursor: u64,
    pub epoch: u32,
    pub head: Option<LogHead>,
}

impl StoredDoc {
    pub fn epoch(&self) -> u32 {
        self.stamp().epoch
    }

    /// Bytes on disk, the base and its log.
    pub fn size(&self) -> usize {
        self.base.len() + self.log_bytes()
    }

    fn log_bytes(&self) -> usize {
        self.rows.iter().map(|row| row.bytes.len()).sum()
    }

    fn stamp(&self) -> Stamp {
        match self.rows.last() {
            // Rows recovered beside a base of an older Halterio: that base's
            // own cursor stays the claim.
            Some(row) if self.base_id.is_some() => row.stamp,
            _ => self.base_stamp,
        }
    }

    /// Import the base and its log into a fresh doc.
    pub fn open(&self) -> Result<OpenedDoc, String> {
        let import_base = || {
            let doc = LoroDoc::new();
            doc.import(&self.base).map_err(|e| e.to_string())?;
            Ok::<_, String>(doc)
        };
        let doc = import_base()?;
        // One by one, in the order they were saved, on an attached doc.
        // `import_batch`, or importing while detached, was hundreds of times
        // slower on a long log.
        let whole = self
            .rows
            .iter()
            .filter(|row| !row.bytes.is_empty())
            .all(|row| imports(&doc, &row.bytes));
        if whole {
            return Ok(self.opened(doc, self.stamp(), self.base_id));
        }
        // A row that can't be read: the chat as the save before it left it,
        // with that save's cursor, so a synced chat downloads the rest. The
        // next save writes a new base.
        let doc = import_base()?;
        let mut stamp = self.base_stamp;
        for row in &self.rows {
            if !row.bytes.is_empty() && !imports(&doc, &row.bytes) {
                tracing::error!(chat = %self.doc_id, row = row.id,
                    "chat log: unreadable row; opening the chat as of the save before it");
                break;
            }
            if self.base_id.is_some() {
                stamp = row.stamp;
            }
        }
        Ok(self.opened(doc, stamp, None))
    }

    fn opened(&self, doc: LoroDoc, stamp: Stamp, base_id: Option<i64>) -> OpenedDoc {
        let head = base_id.map(|base_id| LogHead {
            base_id,
            vv: doc.oplog_vv(),
            segment: Segment::new(doc.oplog_vv()),
            base_bytes: self.base.len(),
            log_bytes: self.log_bytes(),
            rows: self.rows.len(),
            last_row: self.rows.last().map_or(0, |row| row.id),
            stamp,
        });
        OpenedDoc {
            doc,
            cursor: stamp.cursor,
            epoch: stamp.epoch,
            head,
        }
    }

    /// The whole chat as one snapshot.
    pub fn into_snapshot(self) -> Result<Vec<u8>, StoreError> {
        Ok(self.into_snapshot_with_cursor()?.0)
    }

    pub(crate) fn into_snapshot_with_cursor(self) -> Result<(Vec<u8>, u64, u32), StoreError> {
        let stamp = self.stamp();
        if self.log_bytes() == 0 {
            return Ok((self.base, stamp.cursor, stamp.epoch));
        }
        let opened = self.open().map_err(StoreError::Doc)?;
        Ok((
            export(&opened.doc, ExportMode::Snapshot)?,
            opened.cursor,
            opened.epoch,
        ))
    }
}

/// Writes one chat's saves. One per open chat; its calls are serialized by
/// the owner.
pub struct ChatLog {
    store: Arc<DocsStore>,
    doc_id: String,
    head: Option<LogHead>,
}

impl ChatLog {
    /// `head` is where the stored chat this doc was opened from ends. Without
    /// one the first save writes the whole chat.
    pub fn new(store: Arc<DocsStore>, doc_id: impl Into<String>, head: Option<LogHead>) -> Self {
        Self {
            store,
            doc_id: doc_id.into(),
            head,
        }
    }

    /// Bytes on disk as of the last save.
    pub fn size(&self) -> usize {
        self.head.as_ref().map_or(0, |h| h.base_bytes + h.log_bytes)
    }

    /// Whether saves since the last whole snapshot are in the log.
    pub fn has_log(&self) -> bool {
        self.head.as_ref().is_some_and(|h| h.log_bytes > 0)
    }

    /// Whether [`Fold::Quiet`] would fold what is logged now.
    pub fn quiet_fold_due(&self) -> bool {
        self.head
            .as_ref()
            .is_some_and(|h| h.rows > 0 && h.due(0, Fold::Quiet))
    }

    /// Save what changed since the last save, with `cursor` (`None` keeps the
    /// stored one, for a chat with no room). Sample the cursor BEFORE calling:
    /// the content is exported in here, so it can only be newer. Returns
    /// whether anything was written. After an error nothing is, and the next
    /// call covers the same range.
    pub fn save(
        &mut self,
        doc: &LoroDoc,
        cursor: Option<RoomCursor>,
        fold: Fold,
    ) -> Result<bool, StoreError> {
        // All read before the export. Edits that land meanwhile are in the
        // bytes but not in `upto`, so the next save writes them once more
        // (importing twice changes nothing) and none is ever skipped.
        let acked = self.store.saved_with_next(&self.doc_id);
        let uncommitted = doc.get_pending_txn_len() > 0;
        let upto = doc.oplog_vv();
        // An outbox write can fail after its content was saved: the save that
        // finds nothing new still records what the room is owed.
        let outbox_moved = !acked.is_empty() || self.store.outbox_write_failed(&self.doc_id);
        let Some(head) = &self.head else {
            self.write_base(doc, upto, cursor, &acked, true)?;
            return Ok(true);
        };
        let stamp_moved = cursor.is_some_and(|c| {
            (c.cursor, c.epoch, true) != (head.stamp.cursor, head.stamp.epoch, head.stamp.verified)
        });
        let content_moved = uncommitted || upto != head.vv;
        let delta = if content_moved {
            export(doc, ExportMode::updates(&head.vv))?
        } else {
            Vec::new()
        };
        let fold = head.due(delta.len(), fold);
        if !content_moved && !stamp_moved && !outbox_moved && !fold {
            return Ok(false);
        }
        if fold && self.write_base(doc, upto.clone(), cursor, &acked, content_moved)? {
            return Ok(true);
        }
        if !content_moved && !stamp_moved {
            if !outbox_moved {
                return Ok(false);
            }
            self.save_outbox(&acked)?;
        } else if !self.append(doc, delta, upto.clone(), cursor, &acked)? {
            // Another writer replaced or deleted the base under this doc.
            // The last whole write wins, as it always has.
            self.head = None;
            self.write_base(doc, upto, cursor, &acked, true)?;
        }
        Ok(true)
    }

    /// Nothing new in the chat, only in what the room has or is owed.
    fn save_outbox(&self, acked: &[String]) -> Result<(), StoreError> {
        store_blocking(|| -> Result<(), StoreError> {
            let mut conn = self.store.conn();
            let tx = conn.transaction()?;
            self.store.finish_save(&tx, &self.doc_id, acked)?;
            Ok(tx.commit()?)
        })?;
        self.store.forget_acknowledged(&self.doc_id, acked);
        Ok(())
    }

    /// `Ok(false)`, with nothing written: the base this log follows is no
    /// longer the stored one.
    fn append(
        &mut self,
        doc: &LoroDoc,
        delta: Vec<u8>,
        upto: VersionVector,
        cursor: Option<RoomCursor>,
        acked: &[String],
    ) -> Result<bool, StoreError> {
        let Some(head) = &mut self.head else {
            return Ok(false);
        };
        let mut stamp = stamp_of(cursor, head.stamp);
        stamp.saved_at = now_ms().max(head.stamp.saved_at + 1);
        let row = NewRow {
            store: &self.store,
            doc_id: &self.doc_id,
            base_id: head.base_id,
            stamp,
            acked,
        };
        let mut merged = None;
        if head.segment.rows + 1 >= SEGMENT_ROWS {
            let bytes = export(doc, ExportMode::updates(&head.segment.from))?;
            if let Some(id) = row.write(&bytes, Some((&head.segment, head.last_row)))? {
                merged = Some((id, bytes.len()));
            }
        }
        if let Some((id, len)) = merged {
            head.rows -= head.segment.rows;
            head.log_bytes -= head.segment.bytes;
            head.segment = Segment::new(upto.clone());
            head.last_row = id;
            head.log_bytes += len;
        } else {
            let Some(id) = row.write(&delta, None)? else {
                return Ok(false);
            };
            if head.segment.rows + 1 >= SEGMENT_ROWS {
                // Its rows weren't there as expected: leave them, start over.
                head.segment = Segment::new(upto.clone());
            } else {
                if head.segment.rows == 0 {
                    head.segment.first_row = id;
                }
                head.segment.rows += 1;
                head.segment.bytes += delta.len();
            }
            head.last_row = id;
            head.log_bytes += delta.len();
        }
        head.rows += 1;
        head.vv = upto;
        head.stamp = stamp;
        self.store.forget_acknowledged(&self.doc_id, acked);
        Ok(true)
    }

    /// Write the whole chat as a new base and drop the log it replaces, in
    /// one transaction. `Ok(false)`, with nothing written: this writer has a
    /// log, but the stored one isn't it any more (its base was replaced or
    /// deleted), or holds something this doc doesn't.
    fn write_base(
        &mut self,
        doc: &LoroDoc,
        upto: VersionVector,
        cursor: Option<RoomCursor>,
        acked: &[String],
        content_moved: bool,
    ) -> Result<bool, StoreError> {
        let bytes = export(doc, ExportMode::Snapshot)?;
        let base_id = new_base_id();
        let doc_id = &self.doc_id;
        let head = self.head.as_ref();
        let stamp = store_blocking(|| -> Result<Option<Stamp>, StoreError> {
            let mut conn = self.store.conn();
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(head) = head
                && !log_is_covered(&tx, doc_id, head, &upto)?
            {
                return Ok(None);
            }
            let before = match head {
                Some(head) => Some(head.stamp),
                None => saved_stamp(&tx, doc_id)?,
            };
            let mut stamp = stamp_of(
                cursor,
                before.unwrap_or(Stamp {
                    cursor: 0,
                    epoch: 0,
                    verified: false,
                    saved_at: 0,
                }),
            );
            // Folding alone changes no text: the message index needn't look.
            if content_moved || head.is_none() || cursor_changed(before, stamp) {
                stamp.saved_at = now_ms().max(stamp.saved_at + 1);
            }
            tx.execute(
                "INSERT INTO snapshots (doc_id, bytes, saved_at, cursor, epoch, cursor_verified)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(doc_id) DO UPDATE SET bytes = excluded.bytes,
                     saved_at = excluded.saved_at, cursor = excluded.cursor,
                     epoch = excluded.epoch, cursor_verified = excluded.cursor_verified",
                params![
                    doc_id,
                    bytes,
                    stamp.saved_at,
                    stamp.cursor as i64,
                    stamp.epoch,
                    stamp.verified
                ],
            )?;
            // After the snapshot: its trigger marks the old base replaced.
            tx.execute(
                "INSERT INTO snapshot_bases (doc_id, base_id, vv, replaced) VALUES (?1, ?2, ?3, 0)
                 ON CONFLICT(doc_id) DO UPDATE SET base_id = excluded.base_id,
                     vv = excluded.vv, replaced = 0",
                params![doc_id, base_id, upto.encode()],
            )?;
            tx.execute(
                "DELETE FROM snapshot_deltas WHERE doc_id = ?1",
                params![doc_id],
            )?;
            self.store.finish_save(&tx, doc_id, acked)?;
            tx.commit()?;
            Ok(Some(stamp))
        })?;
        let Some(stamp) = stamp else {
            return Ok(false);
        };
        self.head = Some(LogHead {
            base_id,
            segment: Segment::new(upto.clone()),
            vv: upto,
            base_bytes: bytes.len(),
            log_bytes: 0,
            rows: 0,
            last_row: 0,
            stamp,
        });
        self.store.forget_acknowledged(&self.doc_id, acked);
        Ok(true)
    }
}

/// One more row of a log, with everything its save records.
struct NewRow<'a> {
    store: &'a DocsStore,
    doc_id: &'a str,
    base_id: i64,
    stamp: Stamp,
    acked: &'a [String],
}

impl NewRow<'_> {
    /// Add the row, in place of the rows of `segment` up to the given one if
    /// there is a segment. `None`, with nothing written: the base is gone, or
    /// the segment's rows aren't the ones this writer put there.
    fn write(
        &self,
        bytes: &[u8],
        segment: Option<(&Segment, i64)>,
    ) -> Result<Option<i64>, StoreError> {
        store_blocking(|| {
            let mut conn = self.store.conn();
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let added = tx.execute(
                "INSERT INTO snapshot_deltas
                     (doc_id, base_id, saved_at, cursor, epoch, cursor_verified, bytes)
                 SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7 WHERE EXISTS
                     (SELECT 1 FROM snapshot_bases
                      WHERE doc_id = ?1 AND base_id = ?2 AND replaced = 0)",
                params![
                    self.doc_id,
                    self.base_id,
                    self.stamp.saved_at,
                    self.stamp.cursor as i64,
                    self.stamp.epoch,
                    self.stamp.verified,
                    bytes
                ],
            )?;
            if added == 0 {
                return Ok(None);
            }
            let id = tx.last_insert_rowid();
            if let Some((segment, last_row)) = segment {
                let dropped = tx.execute(
                    "DELETE FROM snapshot_deltas WHERE doc_id = ?1 AND id BETWEEN ?2 AND ?3",
                    params![self.doc_id, segment.first_row, last_row],
                )?;
                if dropped != segment.rows {
                    return Ok(None);
                }
            }
            self.store.finish_save(&tx, self.doc_id, self.acked)?;
            tx.commit()?;
            Ok(Some(id))
        })
    }
}

impl DocsStore {
    /// The stored chat, read as of one moment. Every reader of a chat goes
    /// through here: a row of `snapshots` alone may be older than the chat.
    pub fn load_stored(&self, doc_id: &str) -> Result<Option<StoredDoc>, StoreError> {
        store_blocking(|| {
            let mut conn = self.conn();
            let tx = conn.transaction()?;
            let Some((base, base_stamp)) = tx
                .query_row(
                    "SELECT bytes, saved_at, COALESCE(cursor, 0), COALESCE(epoch, 0), cursor_verified
                     FROM snapshots WHERE doc_id = ?1",
                    params![doc_id],
                    |row| {
                        Ok((
                            row.get::<_, Vec<u8>>(0)?,
                            Stamp {
                                saved_at: row.get(1)?,
                                cursor: row.get::<_, i64>(2)? as u64,
                                epoch: row.get(3)?,
                                verified: row.get(4)?,
                            },
                        ))
                    },
                )
                .optional()?
            else {
                return Ok(None);
            };
            let base_row = tx
                .query_row(
                    "SELECT base_id, vv, replaced FROM snapshot_bases WHERE doc_id = ?1",
                    params![doc_id],
                    |row| {
                        Ok((
                            row.get::<_, i64>(0)?,
                            row.get::<_, Vec<u8>>(1)?,
                            row.get::<_, bool>(2)?,
                        ))
                    },
                )
                .optional()?;
            let mut stored = StoredDoc {
                doc_id: doc_id.to_string(),
                base,
                base_stamp,
                rows: Vec::new(),
                base_id: None,
            };
            if let Some((base_id, vv, replaced)) = base_row {
                let rows = {
                    let mut query = tx.prepare_cached(
                        "SELECT id, bytes, saved_at, cursor, epoch, cursor_verified
                         FROM snapshot_deltas WHERE doc_id = ?1 AND base_id = ?2 ORDER BY id",
                    )?;
                    query
                        .query_map(params![doc_id, base_id], |row| {
                            Ok(Row {
                                id: row.get(0)?,
                                bytes: row.get(1)?,
                                stamp: Stamp {
                                    saved_at: row.get(2)?,
                                    cursor: row.get::<_, i64>(3)? as u64,
                                    epoch: row.get(4)?,
                                    verified: row.get(5)?,
                                },
                            })
                        })?
                        .collect::<Result<Vec<_>, _>>()?
                };
                if !replaced {
                    stored.base_id = Some(base_id);
                    stored.rows = rows;
                } else if !rows.is_empty() {
                    // An older Halterio saved the chat over our base without
                    // knowing its log. If it went on from that base, the log
                    // is still part of this chat's history and merges, as two
                    // devices' edits do. Any other content is another doc.
                    if continues(&stored.base, &vv) {
                        tracing::info!(chat = %doc_id, rows = rows.len(),
                            "chat log: merging what an older version of Halterio couldn't see");
                        stored.rows = rows;
                    } else {
                        tracing::warn!(chat = %doc_id, rows = rows.len(),
                            "chat log: the snapshot was replaced; its old log doesn't apply");
                    }
                }
            }
            Ok(Some(stored))
        })
    }
}

/// Import one log row; `false` when it is unreadable or what it builds on is
/// missing.
fn imports(doc: &LoroDoc, bytes: &[u8]) -> bool {
    doc.import(bytes)
        .is_ok_and(|status| status.pending.is_none())
}

/// Whether `snapshot` holds everything the base with version `vv` held.
fn continues(snapshot: &[u8], vv: &[u8]) -> bool {
    let Ok(vv) = VersionVector::decode(vv) else {
        return false;
    };
    // An empty base is contained in anything, which proves nothing.
    !vv.is_empty()
        && LoroDoc::decode_import_blob_meta(snapshot, false)
            .is_ok_and(|meta| meta.partial_end_vv.includes_vv(&vv))
}

/// Whether the stored log is still `head`'s, and a new base up to `upto` holds
/// all of it. The rows this writer read or wrote itself are; any other is
/// checked by its content.
fn log_is_covered(
    tx: &Transaction<'_>,
    doc_id: &str,
    head: &LogHead,
    upto: &VersionVector,
) -> Result<bool, StoreError> {
    let ours = tx
        .query_row(
            "SELECT base_id = ?2 AND replaced = 0 FROM snapshot_bases WHERE doc_id = ?1",
            params![doc_id, head.base_id],
            |row| row.get::<_, bool>(0),
        )
        .optional()?;
    if ours != Some(true) {
        return Ok(false);
    }
    let (rows, last): (usize, i64) = tx.query_row(
        "SELECT COUNT(*), COALESCE(MAX(id), 0) FROM snapshot_deltas WHERE doc_id = ?1",
        params![doc_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if (rows, last) == (head.rows, head.last_row) {
        return Ok(true);
    }
    let mut query =
        tx.prepare("SELECT bytes FROM snapshot_deltas WHERE doc_id = ?1 AND length(bytes) > 0")?;
    let mut rows = query.query(params![doc_id])?;
    while let Some(row) = rows.next()? {
        let bytes: Vec<u8> = row.get(0)?;
        if !LoroDoc::decode_import_blob_meta(&bytes, false)
            .is_ok_and(|meta| upto.includes_vv(&meta.partial_end_vv))
        {
            tracing::warn!(chat = %doc_id, "chat log: another writer's rows; not folding");
            return Ok(false);
        }
    }
    Ok(true)
}

/// What the last save of `doc_id` recorded, without reading any content.
pub(crate) fn saved_stamp(conn: &Connection, doc_id: &str) -> rusqlite::Result<Option<Stamp>> {
    let read = |row: &rusqlite::Row<'_>| {
        Ok(Stamp {
            saved_at: row.get(0)?,
            cursor: row.get::<_, i64>(1)? as u64,
            epoch: row.get(2)?,
            verified: row.get(3)?,
        })
    };
    let logged = conn
        .prepare_cached(
            "SELECT d.saved_at, d.cursor, d.epoch, d.cursor_verified
             FROM snapshot_deltas d JOIN snapshot_bases b
                 ON b.doc_id = d.doc_id AND b.base_id = d.base_id AND b.replaced = 0
             WHERE d.doc_id = ?1 ORDER BY d.id DESC LIMIT 1",
        )?
        .query_row(params![doc_id], read)
        .optional()?;
    if logged.is_some() {
        return Ok(logged);
    }
    conn.prepare_cached(
        "SELECT saved_at, COALESCE(cursor, 0), COALESCE(epoch, 0), cursor_verified
         FROM snapshots WHERE doc_id = ?1",
    )?
    .query_row(params![doc_id], read)
    .optional()
}

/// Drop the log of a base that was just replaced by a plain whole write.
/// Nothing is appended after such a base: the next save writes its own.
pub(crate) fn drop_log(tx: &Transaction<'_>, doc_id: &str) -> rusqlite::Result<()> {
    tx.execute(
        "DELETE FROM snapshot_deltas WHERE doc_id = ?1",
        params![doc_id],
    )?;
    tx.execute(
        "DELETE FROM snapshot_bases WHERE doc_id = ?1",
        params![doc_id],
    )?;
    Ok(())
}

fn stamp_of(cursor: Option<RoomCursor>, before: Stamp) -> Stamp {
    match cursor {
        Some(RoomCursor { cursor, epoch }) => Stamp {
            cursor,
            epoch,
            verified: true,
            ..before
        },
        None => before,
    }
}

fn cursor_changed(before: Option<Stamp>, now: Stamp) -> bool {
    before != Some(now)
}

fn export(doc: &LoroDoc, mode: ExportMode<'_>) -> Result<Vec<u8>, StoreError> {
    doc.export(mode).map_err(|e| StoreError::Doc(e.to_string()))
}

/// Random, so a base id never comes back: a writer that still holds an old
/// one can't append to a later base of the same chat.
fn new_base_id() -> i64 {
    i64::from_le_bytes(uuid::Uuid::new_v4().as_bytes()[..8].try_into().unwrap())
}

#[cfg(test)]
#[path = "chat_log_tests.rs"]
mod tests;
