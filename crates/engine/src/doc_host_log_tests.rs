//! A chat's save log (DAN-121) through the whole host: open, evict, fork,
//! purge, shutdown and a crash between any of them.
use super::*;

fn host(store: &Arc<DocsStore>, edge: bool) -> DocHost {
    DocHost::new(
        store.clone(),
        DocHostConfig {
            device_id: "host".into(),
            default_harness: HarnessId::Mock,
            edge: edge.then(|| EdgeConfig::with_static_token("http://127.0.0.1:1", "test")),
        },
    )
}

fn say(handle: &ChatDocHandle, text: &str) {
    let list = handle.doc.doc().get_list("said");
    list.push(text).unwrap();
    handle.doc.doc().commit();
}

fn said(doc: &loro::LoroDoc) -> Vec<String> {
    doc.get_list("said")
        .to_vec()
        .into_iter()
        .map(|v| v.as_string().unwrap().to_string())
        .collect()
}

fn rows(store: &DocsStore, chat: &str) -> i64 {
    rusqlite::Connection::open(store.database_path().unwrap())
        .unwrap()
        .query_row(
            "SELECT COUNT(*) FROM snapshot_deltas WHERE doc_id = ?1",
            [chat],
            |r| r.get(0),
        )
        .unwrap()
}

/// What an older Halterio, which reads this row alone, would show.
fn base_only(store: &DocsStore, chat: &str) -> Vec<String> {
    let bytes: Vec<u8> = rusqlite::Connection::open(store.database_path().unwrap())
        .unwrap()
        .query_row(
            "SELECT bytes FROM snapshots WHERE doc_id = ?1",
            [chat],
            |r| r.get(0),
        )
        .unwrap();
    let doc = loro::LoroDoc::new();
    doc.import(&bytes).unwrap();
    said(&doc)
}

/// The database as a crash right now would leave it.
fn crash(dir: &std::path::Path) -> (tempfile::TempDir, Arc<DocsStore>) {
    let image = tempfile::tempdir().unwrap();
    for file in ["docs.sqlite3", "docs.sqlite3-wal"] {
        let _ = std::fs::copy(dir.join(file), image.path().join(file));
    }
    let store = Arc::new(DocsStore::open(image.path()).unwrap());
    (image, store)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_evicted_chat_reopens_whole_and_leaves_no_log() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DocsStore::open(dir.path()).unwrap());
    let host = host(&store, false);
    let handle = host.open_local("evicted").unwrap();
    for text in ["one", "two", "three"] {
        say(&handle, text);
        host.save_snapshot(&handle);
    }
    assert_eq!(rows(&store, "evicted"), 2);
    say(&handle, "four");
    drop(handle);
    for i in 0..WARM_DOC_CAP + 1 {
        host.open_local(&format!("other-{i}")).unwrap();
    }
    assert!(!lock(&host.inner.handles).contains_key("evicted"));
    // Saved before the chat left memory, whether or not the fold has run.
    let stored = store
        .load_stored("evicted")
        .unwrap()
        .unwrap()
        .open()
        .unwrap();
    assert_eq!(said(&stored.doc), ["one", "two", "three", "four"]);
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while rows(&store, "evicted") > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        base_only(&store, "evicted"),
        ["one", "two", "three", "four"]
    );
    let again = host.open_local("evicted").unwrap();
    say(&again, "five");
    host.save_snapshot(&again);
    assert_eq!(rows(&store, "evicted"), 1, "it goes on from the new base");
    drop(again);
    host.shutdown_workers().await;
    assert_eq!(rows(&store, "evicted"), 0);
    assert_eq!(base_only(&store, "evicted").len(), 5);
}

/// The operations recovered from the outbox aren't in the stored chat: the
/// first save after a crash must write them, or they'd be gone once the room
/// acknowledged them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn operations_recovered_from_the_outbox_are_saved_with_the_next_edit() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DocsStore::open(dir.path()).unwrap());
    let first = host(&store, true);
    let handle = first.open_local("chat").unwrap();
    say(&handle, "saved");
    first.save_snapshot(&handle);
    say(&handle, "only in the outbox");
    let (_image, crashed) = crash(dir.path());
    let log = crashed
        .load_stored("chat")
        .unwrap()
        .unwrap()
        .open()
        .unwrap();
    assert_eq!(said(&log.doc), ["saved"]);

    let second = host(&crashed, true);
    let handle = second.open_local("chat").unwrap();
    assert_eq!(said(handle.doc.doc()), ["saved", "only in the outbox"]);
    for (batch, _) in crashed.pending_chat_updates("chat").unwrap() {
        crashed.acknowledge_with_next_save("chat", &batch);
    }
    say(&handle, "after");
    second.save_snapshot(&handle);
    let stored = crashed
        .load_stored("chat")
        .unwrap()
        .unwrap()
        .open()
        .unwrap();
    assert_eq!(said(&stored.doc), ["saved", "only in the outbox", "after"]);
    first.shutdown_workers().await;
    second.shutdown_workers().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fork_is_on_disk_and_a_purged_chat_is_not() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DocsStore::open(dir.path()).unwrap());
    let host = host(&store, false);
    let fork = host.open_local("fork").unwrap();
    for text in ["a", "b", "c"] {
        say(&fork, text);
        host.persist_fork(&fork).unwrap();
        let (_image, crashed) = crash(dir.path());
        let stored = crashed
            .load_stored("fork")
            .unwrap()
            .unwrap()
            .open()
            .unwrap();
        assert_eq!(said(&stored.doc), said(fork.doc.doc()));
        assert_eq!(stored.epoch, crate::chat2_host::CHAT2_DOC_EPOCH);
    }
    let db = rusqlite::Connection::open(dir.path().join("docs.sqlite3")).unwrap();
    db.execute_batch("CREATE TRIGGER no_disk BEFORE INSERT ON snapshot_deltas BEGIN SELECT RAISE(FAIL,'disk unavailable'); END;").unwrap();
    say(&fork, "d");
    assert!(host.persist_fork(&fork).is_err(), "not published unsaved");
    db.execute_batch("DROP TRIGGER no_disk;").unwrap();
    host.persist_fork(&fork).unwrap();
    assert!(rows(&store, "fork") > 0);
    drop(fork);
    host.purge_chat("fork");
    assert_eq!(rows(&store, "fork"), 0);
    assert!(!store.has_snapshot("fork").unwrap());
    let born_again = host.open_local("fork").unwrap();
    assert!(said(born_again.doc.doc()).is_empty());
    host.shutdown_workers().await;
}

/// A pre-chat2 chat has no room cursor; its saves are incremental all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_without_a_room_saves_into_the_same_log() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DocsStore::open(dir.path()).unwrap());
    let old = SessionDoc::init("old").unwrap();
    old.doc().get_list("said").push("before").unwrap();
    old.doc().commit();
    // Pre-chat2 (no epoch), and no edge to adopt it from.
    store
        .save_snapshot("old", &old.export_snapshot().unwrap())
        .unwrap();
    let host = host(&store, false);
    let handle = host.open_local("old").unwrap();
    assert!(handle.persistence.is_none());
    say(&handle, "one");
    host.save_snapshot(&handle);
    say(&handle, "two");
    host.save_snapshot(&handle);
    assert_eq!(rows(&store, "old"), 1);
    assert_eq!(
        store.snapshot_epoch("old").unwrap(),
        0,
        "still to be adopted"
    );
    let stored = store.load_stored("old").unwrap().unwrap().open().unwrap();
    assert_eq!(said(&stored.doc), ["before", "one", "two"]);
    drop(handle);
    host.shutdown_workers().await;
    assert_eq!(base_only(&store, "old"), ["before", "one", "two"]);
}

/// Closing down writes every chat's last edits before it folds any: a fold
/// can take longer than a quitting app is given.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn closing_down_saves_every_chat_before_folding_one() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DocsStore::open(dir.path()).unwrap());
    let host = host(&store, false);
    let chats: Vec<_> = (0..4)
        .map(|n| host.open_local(&format!("chat-{n}")).unwrap())
        .collect();
    for chat in &chats {
        for text in ["one", "two"] {
            say(chat, text);
            host.save_snapshot(chat);
        }
        say(chat, "last");
    }
    let db = rusqlite::Connection::open(dir.path().join("docs.sqlite3")).unwrap();
    db.execute_batch(
        "CREATE TABLE writes (kind TEXT);
         CREATE TRIGGER saved AFTER INSERT ON snapshot_deltas BEGIN
            INSERT INTO writes VALUES ('save'); END;
         CREATE TRIGGER folded AFTER UPDATE OF base_id ON snapshot_bases BEGIN
            INSERT INTO writes VALUES ('fold'); END;",
    )
    .unwrap();
    host.flush_all();
    let kinds: Vec<String> = db
        .prepare("SELECT kind FROM writes ORDER BY rowid")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(kinds, [["save"; 4], ["fold"; 4]].concat());
    for chat in &chats {
        assert_eq!(base_only(&store, chat.chat_id()), ["one", "two", "last"]);
    }
    drop(chats);
    host.shutdown_workers().await;
}
