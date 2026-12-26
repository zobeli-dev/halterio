use super::*;
use halterio_doc::{
    MessagePart, MessageRole, MessageStatus, SegmentWriter, SessionDoc, SessionMessageEntry,
};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

const CHAT: &str = "chat";
const MIB: usize = 1024 * 1024;

fn at(cursor: u64) -> Option<RoomCursor> {
    Some(RoomCursor { cursor, epoch: 2 })
}

/// Text that doesn't compress to nothing, the same on every run.
fn prose(seed: u64, len: usize) -> String {
    let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    let mut text = String::with_capacity(len + 12);
    while text.len() < len {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        text.push_str(&format!("{:x} ", state >> 20));
    }
    text.truncate(len);
    text
}

/// A chat of `mib` MiB of finished messages.
fn long_chat(mib: usize) -> SessionDoc {
    let doc = SessionDoc::init(CHAT).unwrap();
    for i in 0..mib * 64 {
        doc.push_message(&SessionMessageEntry {
            id: format!("m{i}"),
            role: MessageRole::Assistant,
            parts: vec![MessagePart::Text {
                id: "t".into(),
                text: prose(i as u64 + 1, MIB / 64),
            }],
            created_at: i as i64,
            device_id: "host".into(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        })
        .unwrap();
    }
    doc
}

fn stored(store: &DocsStore) -> OpenedDoc {
    store.load_stored(CHAT).unwrap().unwrap().open().unwrap()
}

fn log_for(store: &Arc<DocsStore>, opened: Option<&OpenedDoc>) -> ChatLog {
    ChatLog::new(store.clone(), CHAT, opened.and_then(|o| o.head.clone()))
}

fn count(store: &DocsStore, table: &str) -> i64 {
    store
        .conn()
        .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

fn put(doc: &LoroDoc, key: &str, value: i64) {
    doc.get_map("test").insert(key, value).unwrap();
    doc.commit();
}

fn state(doc: &LoroDoc) -> loro::LoroValue {
    doc.get_deep_value()
}

/// The database as a crash right now would leave it.
fn crash(dir: &Path) -> (tempfile::TempDir, Arc<DocsStore>) {
    let image = tempfile::tempdir().unwrap();
    for file in ["docs.sqlite3", "docs.sqlite3-wal"] {
        let _ = std::fs::copy(dir.join(file), image.path().join(file));
    }
    let store = Arc::new(DocsStore::open(image.path()).unwrap());
    (image, store)
}

/// Bytes SQLite itself writes: every changed page to the WAL, and what a
/// checkpoint copies from there into the database.
struct Written {
    pages: i64,
    since_checkpoint: i64,
    database: u64,
}

impl Written {
    fn start(store: &DocsStore) -> Self {
        // Checkpoints are run here instead, to count what they copy.
        let conn = store.conn();
        conn.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
        Self::checkpoint(&conn);
        let pages = Self::pages(&conn);
        Self {
            pages,
            since_checkpoint: pages,
            database: 0,
        }
    }

    fn pages(conn: &Connection) -> i64 {
        let (mut current, mut high) = (0, 0);
        // SAFETY: the handle is `conn`'s own, open for the call.
        let code = unsafe {
            rusqlite::ffi::sqlite3_db_status(
                conn.handle(),
                rusqlite::ffi::SQLITE_DBSTATUS_CACHE_WRITE,
                &mut current,
                &mut high,
                0,
            )
        };
        assert_eq!(code, rusqlite::ffi::SQLITE_OK);
        i64::from(current)
    }

    fn checkpoint(conn: &Connection) -> u64 {
        let frames: i64 = conn
            .query_row("PRAGMA wal_checkpoint(RESTART)", [], |r| r.get(2))
            .unwrap();
        frames.max(0) as u64 * 4096
    }

    /// After each save: checkpoint once 1000 pages are waiting, as SQLite's
    /// own auto-checkpoint does.
    fn saved(&mut self, store: &DocsStore) {
        let conn = store.conn();
        let pages = Self::pages(&conn);
        if pages - self.since_checkpoint >= 1000 {
            self.database += Self::checkpoint(&conn);
            self.since_checkpoint = pages;
        }
    }

    fn total(self, store: &DocsStore) -> u64 {
        let conn = store.conn();
        let wal = (Self::pages(&conn) - self.pages) as u64 * (4096 + 24);
        wal + self.database + Self::checkpoint(&conn)
    }
}

/// A reply streamed into a chat of `mib` MiB: `saves` ticks of about 400 bytes
/// of text each, `save` after every one. Returns the text's size.
fn stream(doc: &SessionDoc, saves: usize, mut save: impl FnMut(u64)) -> usize {
    let mut writer = SegmentWriter::begin(doc, "live", "host", 1).unwrap();
    let mut text = String::new();
    for i in 0..saves {
        text.push_str(&prose(i as u64 + 7_000, 400));
        writer
            .sync(&[MessagePart::Text {
                id: "p".into(),
                text: text.clone(),
            }])
            .unwrap();
        save(i as u64 + 1);
    }
    text.len()
}

/// The issue itself: a long chat, hundreds of streaming saves. What reaches
/// the database and its WAL follows what was added, not saves × chat size.
#[test]
fn streaming_saves_write_what_changed_not_the_whole_chat() {
    const SAVES: usize = 600;
    let measure = |whole: bool| {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let doc = long_chat(3);
        let mut log = log_for(&store, None);
        log.save(doc.doc(), at(0), Fold::Full).unwrap();
        let size = log.size();
        let mut written = Written::start(&store);
        let added = stream(&doc, SAVES, |cursor| {
            if whole {
                // What every save did before.
                store
                    .save_verified_snapshot_with_cursor(
                        CHAT,
                        &doc.export_snapshot().unwrap(),
                        cursor,
                        2,
                    )
                    .unwrap();
            } else {
                assert!(log.save(doc.doc(), at(cursor), Fold::Full).unwrap());
            }
            written.saved(&store);
        });
        let opened = stored(&store);
        assert_eq!(opened.cursor, SAVES as u64);
        assert_eq!(state(&opened.doc), state(doc.doc()));
        (size, added, written.total(&store))
    };
    let (size, added, now) = measure(false);
    let (_, _, before) = measure(true);
    eprintln!(
        "chat {size} bytes on disk, {SAVES} saves adding {added} bytes of text: \
         {before} bytes written before, {now} now ({}x less)",
        before / now
    );
    // Each save costs its own rows' pages, twice (WAL, then the database).
    assert!(now < SAVES as u64 * 32 * 1024, "{now}");
    assert!(before > 100 * now, "{before} against {now}");
}

/// Bytes this process handed to the disk, as macOS counts them.
#[cfg(target_os = "macos")]
fn process_writes() -> u64 {
    unsafe extern "C" {
        fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut u64) -> i32;
    }
    let mut info = [0u64; 64];
    // SAFETY: flavor 4 fills a `rusage_info_v4`, 37 words; the buffer has 64.
    let code = unsafe { proc_pid_rusage(std::process::id() as i32, 4, info.as_mut_ptr()) };
    assert_eq!(code, 0);
    info[29] // ri_logical_writes
}

/// `HALTERIO_SAVES=before|after`, run alone: what macOS says the process
/// wrote for the same stream, checkpoints and all.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "a measurement; run it alone"]
fn measure_process_writes() {
    let whole = std::env::var("HALTERIO_SAVES").as_deref() == Ok("before");
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DocsStore::open(dir.path()).unwrap());
    let doc = long_chat(3);
    let mut log = log_for(&store, None);
    log.save(doc.doc(), at(0), Fold::Full).unwrap();
    let start = process_writes();
    let clock = Instant::now();
    stream(&doc, 600, |cursor| {
        if whole {
            let bytes = doc.export_snapshot().unwrap();
            store
                .save_verified_snapshot_with_cursor(CHAT, &bytes, cursor, 2)
                .unwrap();
        } else {
            log.save(doc.doc(), at(cursor), Fold::Full).unwrap();
        }
    });
    eprintln!(
        "whole={whole} chat={} logical_writes={} elapsed={:?}",
        log.size(),
        process_writes() - start,
        clock.elapsed()
    );
}

/// The longest log a chat can have costs a cold open little beside its base.
#[test]
fn opening_a_chat_with_the_longest_log_stays_quick() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DocsStore::open(dir.path()).unwrap());
    let doc = long_chat(5);
    let mut log = log_for(&store, None);
    log.save(doc.doc(), at(0), Fold::Full).unwrap();
    let time = || {
        let clock = Instant::now();
        let opened = stored(&store);
        (clock.elapsed(), opened)
    };
    let (base_only, _) = time();
    // A second device writes too, so the rows carry concurrent edits.
    let phone = SessionDoc::from_doc(LoroDoc::new());
    phone.doc().import(&doc.export_snapshot().unwrap()).unwrap();
    let mut longest = 0;
    let mut slowest = std::time::Duration::ZERO;
    let mut seen = phone.doc().oplog_vv();
    let mut folds = 0;
    // About 3 MB of deltas on a 10 MB base: only the row bound folds it.
    stream(&doc, 6_500, |cursor| {
        if cursor % 16 == 0 {
            let unseen = ExportMode::updates(&seen);
            let unseen = doc.doc().export(unseen).unwrap();
            phone.doc().import(&unseen).unwrap();
            seen = phone.doc().oplog_vv();
            put(phone.doc(), "phone", cursor as i64);
            put(doc.doc(), "host", cursor as i64);
            doc.doc()
                .import(&phone.doc().export(ExportMode::updates(&seen)).unwrap())
                .unwrap();
            seen = phone.doc().oplog_vv();
        }
        log.save(doc.doc(), at(cursor), Fold::Full).unwrap();
        let head = log.head.as_ref().unwrap();
        assert!(head.rows <= FULL_ROWS);
        if head.rows == FULL_ROWS {
            let (took, opened) = time();
            assert_eq!(opened.head.unwrap().rows, FULL_ROWS);
            longest = cursor;
            slowest = took;
        }
        folds += usize::from(head.rows == 0);
    });
    let (whole, opened) = time();
    assert_eq!(state(&opened.doc), state(doc.doc()));
    assert_eq!(folds, 1, "6,500 saves rewrote the chat once");
    eprintln!(
        "open: base {base_only:?}, with {longest} saves logged {slowest:?}, folded {whole:?}"
    );
    assert!(slowest < std::time::Duration::from_secs(2), "{slowest:?}");
}

/// Saves become one row in the save that makes the segment, or not at all.
#[test]
fn a_segment_replaces_exactly_its_own_rows() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DocsStore::open(dir.path()).unwrap());
    let doc = SessionDoc::init(CHAT).unwrap();
    let mut log = log_for(&store, None);
    log.save(doc.doc(), at(0), Fold::Full).unwrap();
    let save = |log: &mut ChatLog, n: usize| {
        put(doc.doc(), &format!("k{n}"), n as i64);
        log.save(doc.doc(), at(n as u64), Fold::Full)
    };
    for n in 1..SEGMENT_ROWS {
        save(&mut log, n).unwrap();
    }
    assert_eq!(count(&store, "snapshot_deltas"), SEGMENT_ROWS as i64 - 1);
    let before = state(&stored(&store).doc);
    store
        .conn()
        .execute_batch(
            "CREATE TEMP TRIGGER fail BEFORE DELETE ON snapshot_deltas
             BEGIN SELECT RAISE(FAIL, 'disk'); END",
        )
        .unwrap();
    assert!(save(&mut log, SEGMENT_ROWS).is_err());
    let (_image, crashed) = crash(dir.path());
    assert_eq!(state(&stored(&crashed).doc), before);
    store.conn().execute_batch("DROP TRIGGER fail").unwrap();
    save(&mut log, SEGMENT_ROWS).unwrap();
    assert_eq!(count(&store, "snapshot_deltas"), 1);
    let (_image, crashed) = crash(dir.path());
    assert_eq!(state(&stored(&crashed).doc), state(doc.doc()));
    assert_eq!(stored(&crashed).cursor, SEGMENT_ROWS as u64);

    // Another writer's row in the middle stays, and so do the rows around it.
    let second = stored(&store);
    let mut second_log = log_for(&store, Some(&second));
    for n in 1..=2 * SEGMENT_ROWS {
        save(&mut log, 1000 + n).unwrap();
        if n == 10 {
            put(&second.doc, "second", 1);
            second_log.save(&second.doc, at(1), Fold::Full).unwrap();
        }
    }
    let both = stored(&store).doc;
    assert!(both.get_map("test").get("second").is_some());
    doc.doc()
        .import(&second.doc.export(ExportMode::all_updates()).unwrap())
        .unwrap();
    assert_eq!(state(&both), state(doc.doc()));
}

/// A crash after any save, folds included, reopens to that save: content,
/// cursor and what the next save continues from.
#[test]
fn a_crash_after_any_save_reopens_to_it() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DocsStore::open(dir.path()).unwrap());
    let doc = SessionDoc::init(CHAT).unwrap();
    let mut log = log_for(&store, None);
    for step in 1..=40u64 {
        doc.doc()
            .get_text("body")
            .insert(0, &prose(step, 3000))
            .unwrap();
        doc.doc().commit();
        let fold = match step % 9 {
            0 => Fold::Close,
            _ => Fold::Full,
        };
        assert!(log.save(doc.doc(), at(step), fold).unwrap());
        assert_eq!(
            count(&store, "snapshot_deltas") == 0,
            step == 1 || step % 9 == 0
        );
        let (_image, crashed) = crash(dir.path());
        let opened = stored(&crashed);
        assert_eq!((opened.cursor, opened.epoch), (step, 2));
        assert_eq!(state(&opened.doc), state(doc.doc()));
        assert!(crashed.snapshot_cursor_verified(CHAT).unwrap());
        // And it goes on from there.
        let mut next = log_for(&crashed, Some(&opened));
        put(&opened.doc, "after", 1);
        next.save(&opened.doc, at(step + 1), Fold::Full).unwrap();
        assert_eq!(
            count(&crashed, "snapshot_deltas"),
            count(&store, "snapshot_deltas") + 1
        );
        assert_eq!(state(&stored(&crashed).doc), state(&opened.doc));
    }
}

/// A save that fails at any statement leaves the last committed state, and
/// the next one writes the range it missed.
#[test]
fn a_failed_save_changes_nothing_and_the_next_covers_it() {
    let failures = [
        ("INSERT ON snapshot_deltas", Fold::Full),
        ("DELETE ON chat_outbox", Fold::Full),
        ("INSERT ON snapshots", Fold::Close),
        ("UPDATE ON snapshots", Fold::Close),
        ("INSERT ON snapshot_bases", Fold::Close),
        ("UPDATE OF base_id ON snapshot_bases", Fold::Close),
        ("DELETE ON snapshot_deltas", Fold::Close),
        ("DELETE ON chat_outbox", Fold::Close),
    ];
    for (statement, fold) in failures {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let doc = SessionDoc::init(CHAT).unwrap();
        let mut log = log_for(&store, None);
        for step in 1..=3 {
            put(doc.doc(), "step", step);
            log.save(doc.doc(), at(step as u64), Fold::Full).unwrap();
        }
        let before = state(&stored(&store).doc);
        store.enqueue_chat_update(CHAT, "batch", b"x").unwrap();
        store.acknowledge_with_next_save(CHAT, "batch");
        store
            .conn()
            .execute_batch(&format!(
                "CREATE TEMP TRIGGER fail BEFORE {statement} BEGIN SELECT RAISE(FAIL, 'disk'); END"
            ))
            .unwrap();
        put(doc.doc(), "missed", 4);
        for _ in 0..2 {
            assert!(log.save(doc.doc(), at(4), fold).is_err(), "{statement}");
        }
        for seen in [store.clone(), crash(dir.path()).1] {
            let opened = stored(&seen);
            assert_eq!(state(&opened.doc), before, "{statement}");
            assert_eq!(opened.cursor, 3, "{statement}");
            assert_eq!(seen.pending_chat_updates(CHAT).unwrap().len(), 1);
        }
        store.conn().execute_batch("DROP TRIGGER fail").unwrap();
        put(doc.doc(), "later", 5);
        assert!(log.save(doc.doc(), at(5), fold).unwrap());
        let opened = stored(&store);
        assert_eq!(state(&opened.doc), state(doc.doc()), "{statement}");
        assert_eq!(opened.cursor, 5);
        assert!(store.pending_chat_updates(CHAT).unwrap().is_empty());
        assert!(
            !log.save(doc.doc(), at(5), Fold::Full).unwrap(),
            "nothing left"
        );
    }
}

/// The writer the test below kills: edit `n`, save it with cursor `n`, say so.
#[test]
#[ignore = "run by a_killed_writer_never_leaves_half_a_save"]
fn killed_writer() {
    let Ok(dir) = std::env::var("HALTERIO_KILLED_WRITER") else {
        return;
    };
    let store = Arc::new(DocsStore::open(dir).unwrap());
    let opened = store.load_stored(CHAT).unwrap().map(|s| s.open().unwrap());
    let mut log = log_for(&store, opened.as_ref());
    let doc = opened.map_or_else(LoroDoc::new, |o| o.doc);
    for n in doc.get_list("log").len() as u64 + 1.. {
        doc.get_list("log").push(prose(n, 2000)).unwrap();
        doc.commit();
        let fold = if n % 5 == 0 { Fold::Close } else { Fold::Full };
        log.save(&doc, at(n), fold).unwrap();
        println!("saved {n}");
    }
}

/// SIGKILL at any moment, mid-transaction and mid-fold too: what reopens is
/// one whole save, at least the last one reported.
#[test]
fn a_killed_writer_never_leaves_half_a_save() {
    use std::io::BufRead;
    let dir = tempfile::tempdir().unwrap();
    let mut total = 0;
    for round in 0..12u64 {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "--ignored",
                "--nocapture",
                "chat_log::tests::killed_writer",
            ])
            .env("HALTERIO_KILLED_WRITER", dir.path())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut reported = 0;
        let mut seen = 0;
        for line in std::io::BufReader::new(child.stdout.take().unwrap()).lines() {
            let line = line.unwrap();
            if let Some((_, n)) = line.split_once("saved ") {
                reported = n.trim().parse::<u64>().unwrap();
                seen += 1;
                if seen == 20 + round {
                    std::thread::sleep(std::time::Duration::from_micros(130 * round));
                    child.kill().unwrap();
                }
            }
        }
        child.wait().unwrap();
        let store = DocsStore::open(dir.path()).unwrap();
        let opened = stored(&store);
        let saved = opened.doc.get_list("log").len() as u64;
        assert!(saved >= reported && reported > total, "{saved} {reported}");
        assert_eq!(opened.cursor, saved, "the cursor of exactly this content");
        assert!(opened.head.is_some());
        for n in [1, saved / 2, saved] {
            let text = opened.doc.get_list("log").get(n as usize - 1).unwrap();
            assert_eq!(
                text.get_deep_value(),
                loro::LoroValue::from(prose(n, 2000)),
                "entry {n}"
            );
        }
        total = saved;
    }
}

/// Edits and cursors keep coming while saves run: no save claims a cursor its
/// content doesn't reach, and nothing falls between two saves.
#[test]
fn edits_during_a_save_are_never_skipped_or_claimed_early() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DocsStore::open(dir.path()).unwrap());
    let doc = long_chat(1);
    let cursor = AtomicU64::new(0);
    let done = AtomicBool::new(false);
    let mut log = log_for(&store, None);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for n in 1..=3000u64 {
                put(doc.doc(), "n", n as i64);
                doc.doc().get_list("all").push(n as i64).unwrap();
                doc.doc().commit();
                cursor.store(n, Ordering::Release);
                // Slow enough that many saves land between the edits.
                if n % 8 == 0 {
                    std::thread::sleep(std::time::Duration::from_micros(500));
                }
            }
            done.store(true, Ordering::Release);
        });
        let mut saves = 0;
        loop {
            let last = done.load(Ordering::Acquire);
            let fold = if saves % 23 == 22 {
                Fold::Close
            } else {
                Fold::Full
            };
            log.save(doc.doc(), at(cursor.load(Ordering::Acquire)), fold)
                .unwrap();
            saves += 1;
            if saves % 10 == 0 || last {
                let opened = stored(&store);
                let all = opened.doc.get_list("all").len() as u64;
                assert!(all >= opened.cursor, "cursor ahead of the content");
            }
            if last {
                break;
            }
        }
        assert!(saves > 20, "{saves}");
    });
    let opened = stored(&store);
    assert_eq!(opened.cursor, 3000);
    assert_eq!(state(&opened.doc), state(doc.doc()));
}

/// Edits without a pause, so some land between any two steps of a save. One
/// that a save counted but didn't write leaves a hole the next open finds.
#[test]
fn a_save_never_counts_an_edit_it_did_not_write() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DocsStore::open(dir.path()).unwrap());
    let doc = LoroDoc::new();
    let done = AtomicBool::new(false);
    let mut log = log_for(&store, None);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for n in 0.. {
                put(&doc, "n", n);
                if done.load(Ordering::Acquire) {
                    break;
                }
            }
        });
        let whole = (0..SEGMENT_ROWS * 6).all(|_| {
            log.save(&doc, at(1), Fold::Full).unwrap();
            stored(&store).head.is_some()
        });
        done.store(true, Ordering::Release);
        assert!(whole, "a save skipped an edit");
    });
    log.save(&doc, at(2), Fold::Full).unwrap();
    assert_eq!(stored(&store).doc.oplog_vv(), doc.oplog_vv());
}

#[test]
fn a_save_with_nothing_new_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DocsStore::open(dir.path()).unwrap());
    let doc = SessionDoc::init(CHAT).unwrap();
    let mut log = log_for(&store, None);
    assert!(log.save(doc.doc(), at(3), Fold::Full).unwrap());
    let stamp = store.snapshot_saved_at(CHAT).unwrap();
    for fold in [Fold::Full, Fold::Quiet, Fold::Close] {
        assert!(!log.save(doc.doc(), at(3), fold).unwrap());
    }
    assert_eq!(store.snapshot_saved_at(CHAT).unwrap(), stamp);
    // A cursor alone is a save, lower ones (a reset room) too.
    for cursor in [4, 0] {
        assert!(log.save(doc.doc(), at(cursor), Fold::Full).unwrap());
        assert_eq!(store.snapshot_cursor(CHAT).unwrap(), cursor);
        assert_eq!(stored(&store).cursor, cursor);
    }
    // And no cursor (a chat with no room) keeps the stored one.
    put(doc.doc(), "x", 1);
    log.save(doc.doc(), None, Fold::Full).unwrap();
    assert!(store.snapshot_cursor_verified(CHAT).unwrap());
    log.save(doc.doc(), at(9), Fold::Full).unwrap();
    put(doc.doc(), "x", 2);
    log.save(doc.doc(), None, Fold::Close).unwrap();
    assert_eq!(store.snapshot_cursor(CHAT).unwrap(), 9);
    assert_eq!(store.snapshot_epoch(CHAT).unwrap(), 2);
}

/// The message index reads a chat again when this stamp moved.
#[test]
fn the_change_stamp_moves_with_every_save_and_not_with_a_fold() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DocsStore::open(dir.path()).unwrap());
    let doc = SessionDoc::init(CHAT).unwrap();
    let mut log = log_for(&store, None);
    let mut last = 0;
    for n in 0..50 {
        put(doc.doc(), "n", n);
        let fold = if n % 7 == 6 { Fold::Close } else { Fold::Full };
        log.save(doc.doc(), at(1), fold).unwrap();
        let stamp = store.snapshot_saved_at(CHAT).unwrap().unwrap();
        assert!(stamp > last, "two saves share a stamp");
        last = stamp;
    }
    assert!(log.save(doc.doc(), at(1), Fold::Close).unwrap(), "folds");
    assert_eq!(count(&store, "snapshot_deltas"), 0);
    assert_eq!(store.snapshot_saved_at(CHAT).unwrap(), Some(last));
}

#[test]
fn a_quiet_chat_folds_a_part_full_log_and_leaves_a_short_one() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DocsStore::open(dir.path()).unwrap());
    let doc = SessionDoc::init(CHAT).unwrap();
    let mut log = log_for(&store, None);
    for n in 0..20 {
        put(doc.doc(), "n", n);
        log.save(doc.doc(), at(1), Fold::Full).unwrap();
    }
    let logged = count(&store, "snapshot_deltas");
    assert!(!log.quiet_fold_due());
    assert!(!log.save(doc.doc(), at(1), Fold::Quiet).unwrap());
    assert_eq!(count(&store, "snapshot_deltas"), logged);
    doc.doc()
        .get_text("body")
        .insert(0, &prose(1, MIN_FULL_BYTES / QUIET_FRACTION))
        .unwrap();
    doc.doc().commit();
    log.save(doc.doc(), at(1), Fold::Full).unwrap();
    assert!(log.quiet_fold_due());
    assert!(log.save(doc.doc(), at(1), Fold::Quiet).unwrap());
    assert_eq!(count(&store, "snapshot_deltas"), 0);
    assert_eq!(state(&stored(&store).doc), state(doc.doc()));
}

/// An acknowledged batch leaves the outbox in the save that holds its
/// content, never before.
#[test]
fn an_acknowledged_batch_goes_with_the_save_that_holds_it() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DocsStore::open(dir.path()).unwrap());
    let doc = SessionDoc::init(CHAT).unwrap();
    let mut log = log_for(&store, None);
    log.save(doc.doc(), at(1), Fold::Full).unwrap();
    for id in ["a", "b"] {
        store.enqueue_chat_update(CHAT, id, b"x").unwrap();
    }
    assert!(store.has_pending_chat_updates(CHAT).unwrap());
    store.acknowledge_with_next_save(CHAT, "a");
    assert!(
        store.has_pending_chat_updates(CHAT).unwrap(),
        "b is on its way"
    );
    store.acknowledge_with_next_save(CHAT, "b");
    assert!(
        !store.has_pending_chat_updates(CHAT).unwrap(),
        "the room has both"
    );
    let (_image, crashed) = crash(dir.path());
    assert_eq!(crashed.pending_chat_updates(CHAT).unwrap().len(), 2);
    assert!(
        crashed.has_pending_chat_updates(CHAT).unwrap(),
        "sent again after a crash"
    );
    // Even when nothing else is new.
    assert!(log.save(doc.doc(), at(1), Fold::Full).unwrap());
    assert!(store.pending_chat_updates(CHAT).unwrap().is_empty());
    assert_eq!(count(&store, "snapshot_deltas"), 0, "no row for it");
    assert!(!log.save(doc.doc(), at(1), Fold::Full).unwrap());
}

/// Deleting or replacing a chat's snapshot takes its log, and a writer that
/// still holds the old base writes the chat whole instead of adding to it.
#[test]
fn a_log_never_outlives_or_changes_its_base() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DocsStore::open(dir.path()).unwrap());
    let doc = SessionDoc::init(CHAT).unwrap();
    let mut log = log_for(&store, None);
    for n in 0..3 {
        put(doc.doc(), "n", n);
        log.save(doc.doc(), at(5), Fold::Full).unwrap();
    }
    assert_eq!(count(&store, "snapshot_deltas"), 2);
    let other = SessionDoc::init(CHAT).unwrap();
    put(other.doc(), "other", 1);
    let whole = other.export_snapshot().unwrap();
    let replace: [&dyn Fn(); 4] = [
        &|| store.save_snapshot(CHAT, &whole).unwrap(),
        &|| store.save_snapshot_with_cursor(CHAT, &whole, 0, 2).unwrap(),
        &|| {
            store
                .save_verified_snapshot_with_cursor(CHAT, &whole, 0, 2)
                .unwrap()
        },
        &|| {
            store.delete_snapshot(CHAT).unwrap();
            assert!(store.load_stored(CHAT).unwrap().is_none());
            assert_eq!(store.snapshot_cursor(CHAT).unwrap(), 0);
            store.save_snapshot(CHAT, &whole).unwrap();
        },
    ];
    for replace in replace {
        put(
            doc.doc(),
            "again",
            store.snapshot_saved_at(CHAT).unwrap().unwrap(),
        );
        log.save(doc.doc(), at(5), Fold::Full).unwrap();
        assert!(log.head.as_ref().unwrap().rows > 0 || count(&store, "snapshot_deltas") == 0);
        replace();
        assert_eq!(count(&store, "snapshot_deltas"), 0);
        assert_eq!(count(&store, "snapshot_bases"), 0);
        assert_eq!(store.load_snapshot(CHAT).unwrap().unwrap(), whole);
        // The late writer: the last whole write wins, as before.
        put(doc.doc(), "late", 1);
        log.save(doc.doc(), at(6), Fold::Full).unwrap();
        assert_eq!(count(&store, "snapshot_deltas"), 0);
        assert_eq!(state(&stored(&store).doc), state(doc.doc()));
        assert!(log.save(doc.doc(), at(7), Fold::Full).unwrap());
    }
}

/// A closing chat folds in the background; deleted meanwhile, it stays so.
#[test]
fn a_late_fold_never_brings_a_deleted_chat_back() {
    let (_dir, store, _doc) = chat_with_a_log();
    let opened = stored(&store);
    let mut late = log_for(&store, Some(&opened));
    store.delete_snapshot(CHAT).unwrap();
    assert!(!late.save(&opened.doc, at(5), Fold::Close).unwrap());
    assert!(!store.has_snapshot(CHAT).unwrap());
    let other = SessionDoc::init(CHAT).unwrap().export_snapshot().unwrap();
    store.save_snapshot(CHAT, &other).unwrap();
    assert!(!late.save(&opened.doc, at(5), Fold::Close).unwrap());
    assert_eq!(store.load_snapshot(CHAT).unwrap().unwrap(), other);
}

/// Two writers of one chat (a doc closed late, another opened meanwhile):
/// a fold never drops rows its own doc doesn't have.
#[test]
fn a_fold_keeps_rows_another_writer_added() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DocsStore::open(dir.path()).unwrap());
    let doc = SessionDoc::init(CHAT).unwrap();
    let mut log = log_for(&store, None);
    log.save(doc.doc(), at(1), Fold::Full).unwrap();
    let second = stored(&store);
    let mut second_log = log_for(&store, Some(&second));
    put(&second.doc, "second", 1);
    second_log.save(&second.doc, at(1), Fold::Full).unwrap();
    put(doc.doc(), "first", 1);
    log.save(doc.doc(), at(1), Fold::Close).unwrap();
    let both = stored(&store).doc;
    for key in ["first", "second"] {
        assert!(both.get_map("test").get(key).is_some(), "{key}");
    }
    // Once a writer has the other's edits, it folds.
    doc.doc()
        .import(&second.doc.export(ExportMode::all_updates()).unwrap())
        .unwrap();
    log.save(doc.doc(), at(1), Fold::Close).unwrap();
    assert_eq!(count(&store, "snapshot_deltas"), 0);
    assert_eq!(state(&stored(&store).doc), state(doc.doc()));
}

#[test]
fn an_unreadable_row_opens_the_save_before_it() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DocsStore::open(dir.path()).unwrap());
    let doc = SessionDoc::init(CHAT).unwrap();
    let mut log = log_for(&store, None);
    for n in 1..=4 {
        put(doc.doc(), &format!("k{n}"), n);
        log.save(doc.doc(), at(n as u64), Fold::Full).unwrap();
    }
    store
        .conn()
        .execute(
            "UPDATE snapshot_deltas SET bytes = x'00ff' WHERE cursor = 3",
            [],
        )
        .unwrap();
    let opened = stored(&store);
    assert_eq!(opened.cursor, 2, "the room sends the rest again");
    assert!(opened.doc.get_map("test").get("k2").is_some());
    assert!(opened.doc.get_map("test").get("k3").is_none());
    let mut next = log_for(&store, Some(&opened));
    next.save(&opened.doc, at(2), Fold::Full).unwrap();
    assert_eq!(
        count(&store, "snapshot_deltas"),
        0,
        "a new base replaces it"
    );
}

// ── an older Halterio on the same database ─────────────────────────────────

/// Its read and its save, word for word.
fn old_read(conn: &Connection) -> (Vec<u8>, i64, i64) {
    conn.query_row(
        "SELECT bytes, cursor, epoch FROM snapshots WHERE doc_id = ?1",
        params![CHAT],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .unwrap()
}

fn old_save(conn: &Connection, bytes: &[u8], cursor: i64) {
    conn.execute(
        "INSERT INTO snapshots (doc_id, bytes, saved_at, cursor, epoch, cursor_verified) VALUES (?1, ?2, ?3, ?4, ?5, 1)
             ON CONFLICT(doc_id) DO UPDATE SET bytes = excluded.bytes, saved_at = excluded.saved_at,
                 cursor = excluded.cursor, epoch = excluded.epoch, cursor_verified = 1",
        params![CHAT, bytes, now_ms(), cursor, 2],
    )
    .unwrap();
}

/// A chat saved up to `n = 5`, cursor 5, whose base ends at 1; crashed.
fn chat_with_a_log() -> (tempfile::TempDir, Arc<DocsStore>, SessionDoc) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DocsStore::open(dir.path()).unwrap());
    let doc = SessionDoc::init(CHAT).unwrap();
    let mut log = log_for(&store, None);
    for n in 1..=5 {
        doc.doc().get_list("all").push(n).unwrap();
        doc.doc().commit();
        log.save(doc.doc(), at(n as u64), Fold::Full).unwrap();
    }
    (dir, store, doc)
}

#[test]
fn an_older_version_sees_an_older_chat_with_its_own_cursor() {
    let (dir, _store, _doc) = chat_with_a_log();
    let old = Connection::open(dir.path().join("docs.sqlite3")).unwrap();
    let (bytes, cursor, epoch) = old_read(&old);
    let doc = LoroDoc::new();
    doc.import(&bytes).unwrap();
    assert_eq!(doc.get_list("all").len(), 1);
    assert_eq!((cursor, epoch), (1, 2), "it downloads what it can't see");
}

#[test]
fn a_clean_close_leaves_an_older_version_the_whole_chat() {
    let (dir, store, doc) = chat_with_a_log();
    let opened = stored(&store);
    log_for(&store, Some(&opened))
        .save(&opened.doc, at(5), Fold::Close)
        .unwrap();
    let (bytes, cursor, _) = old_read(&Connection::open(dir.path().join("docs.sqlite3")).unwrap());
    let seen = LoroDoc::new();
    seen.import(&bytes).unwrap();
    assert_eq!(state(&seen), state(doc.doc()));
    assert_eq!(cursor, 5);
}

/// It wrote on in the chat it could see: back on this version, both are there.
#[test]
fn what_an_older_version_added_merges_with_the_log_it_ignored() {
    let (dir, store, _doc) = chat_with_a_log();
    {
        let old = Connection::open(dir.path().join("docs.sqlite3")).unwrap();
        let doc = LoroDoc::new();
        doc.import(&old_read(&old).0).unwrap();
        for n in [100, 101] {
            doc.get_list("all").push(n).unwrap();
            doc.commit();
            old_save(&old, &doc.export(ExportMode::Snapshot).unwrap(), 2);
        }
    }
    let opened = stored(&store);
    let mut all: Vec<i64> = opened
        .doc
        .get_list("all")
        .to_vec()
        .into_iter()
        .map(|v| *v.as_i64().unwrap())
        .collect();
    all.sort_unstable();
    assert_eq!(all, [1, 2, 3, 4, 5, 100, 101]);
    assert_eq!(opened.cursor, 2, "the older version's own claim");
    assert_eq!(store.snapshot_cursor(CHAT).unwrap(), 2);
    assert!(
        opened.head.is_none(),
        "nothing is added after a foreign base"
    );
    log_for(&store, Some(&opened))
        .save(&opened.doc, at(2), Fold::Full)
        .unwrap();
    assert_eq!(count(&store, "snapshot_deltas"), 0);
    assert_eq!(state(&stored(&store).doc), state(&opened.doc));
}

#[test]
fn an_older_version_that_replaces_or_deletes_the_chat_ends_its_log() {
    let (dir, store, _doc) = chat_with_a_log();
    let old = Connection::open(dir.path().join("docs.sqlite3")).unwrap();
    let other = SessionDoc::init(CHAT).unwrap();
    let bytes = other.export_snapshot().unwrap();
    old_save(&old, &bytes, 0);
    assert_eq!(
        store.load_snapshot(CHAT).unwrap().unwrap(),
        bytes,
        "another doc"
    );
    assert_eq!(stored(&store).cursor, 0);

    let (dir, store, _doc) = chat_with_a_log();
    let old = Connection::open(dir.path().join("docs.sqlite3")).unwrap();
    old.execute("DELETE FROM snapshots WHERE doc_id = ?1", params![CHAT])
        .unwrap();
    assert_eq!(count(&store, "snapshot_deltas"), 0);
    assert_eq!(count(&store, "snapshot_bases"), 0);
    old_save(&old, &bytes, 0);
    assert_eq!(store.load_snapshot(CHAT).unwrap().unwrap(), bytes);
}

/// A database of the version before this one: every chat reads the same, and
/// a first save turns it into a base with a log.
#[test]
fn an_old_database_migrates_with_nothing_lost() {
    use crate::store::MIGRATIONS;
    let dir = tempfile::tempdir().unwrap();
    let doc = long_chat(1);
    let bytes = doc.export_snapshot().unwrap();
    {
        let conn = Connection::open(dir.path().join("docs.sqlite3")).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE schema_migrations (
                version INTEGER PRIMARY KEY, applied_at INTEGER NOT NULL) STRICT",
        )
        .unwrap();
        for (index, sql) in MIGRATIONS[..MIGRATIONS.len() - 1].iter().enumerate() {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations VALUES (?1, 0)",
                params![index as i64 + 1],
            )
            .unwrap();
        }
        old_save(&conn, &bytes, 42);
        conn.execute(
            "INSERT INTO snapshots (doc_id, bytes, saved_at) VALUES ('registry1', x'7b7d', 7)",
            [],
        )
        .unwrap();
    }
    let store = Arc::new(DocsStore::open(dir.path()).unwrap());
    assert_eq!(store.load_snapshot("registry1").unwrap().unwrap(), b"{}");
    assert_eq!(store.snapshot_saved_at("registry1").unwrap(), Some(7));
    assert!(!store.snapshot_cursor_verified("registry1").unwrap());
    assert_eq!(
        store.load_snapshot_with_cursor(CHAT).unwrap(),
        Some((bytes, 42, 2)),
        "the same bytes, untouched"
    );
    assert!(store.snapshot_cursor_verified(CHAT).unwrap());
    let opened = stored(&store);
    let mut log = log_for(&store, Some(&opened));
    for n in 0..3 {
        put(&opened.doc, "n", n);
        log.save(&opened.doc, at(43), Fold::Full).unwrap();
        assert_eq!(count(&store, "snapshot_deltas"), n);
    }
    drop(store);
    let store = Arc::new(DocsStore::open(dir.path()).unwrap());
    let again = stored(&store);
    assert_eq!(state(&again.doc), state(&opened.doc));
    assert_eq!(again.cursor, 43);
}

/// An edit whose outbox write failed after its content was saved: the next
/// save has nothing to add, and still leaves the promise to send it.
#[test]
fn a_failed_outbox_write_is_owed_even_by_a_save_with_nothing_new() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DocsStore::open(dir.path()).unwrap());
    let doc = SessionDoc::init(CHAT).unwrap();
    let mut log = log_for(&store, None);
    store.initialize_chat_outbox(CHAT, &[]).unwrap();
    log.save(doc.doc(), at(1), Fold::Full).unwrap();
    store
        .conn()
        .execute_batch(
            "CREATE TEMP TRIGGER fail BEFORE INSERT ON chat_outbox
             BEGIN SELECT RAISE(FAIL, 'disk'); END",
        )
        .unwrap();
    assert!(store.enqueue_chat_update(CHAT, "lost", b"x").is_err());
    log.save(doc.doc(), at(1), Fold::Full).unwrap();
    assert!(!store.chat_outbox_initialized(CHAT).unwrap());
    assert_eq!(count(&store, "snapshot_deltas"), 0);
}
