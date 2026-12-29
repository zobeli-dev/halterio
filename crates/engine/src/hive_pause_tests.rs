//! Pausing a bug (H11): what waits, and that it goes once.

use super::*;
use halterio_proto::SessionStatus;

fn item(store: &HeldStore, bug: &str, n: usize) {
    store.hold(bug, HeldKind::Report, format!("Report {n}"), None);
}

#[test]
fn the_store_keeps_the_newest_and_counts_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let store = HeldStore::open(dir.path().join(STORE_FILE));
    for n in 1..=MAX_HELD + 2 {
        item(&store, "b", n);
    }
    assert_eq!(store.count("b"), MAX_HELD as u32);
    let sending = store.begin("b", "Checkout").unwrap();
    assert_eq!(sending.items, MAX_HELD);
    assert!(!sending.text.contains("Report 2\n"), "the oldest went");
    assert!(sending.text.contains("Report 3"));
    assert!(
        sending.text.contains("2 earlier ones didn’t fit"),
        "{}",
        sending.text
    );
    assert_eq!(store.count("b"), 0, "taken in the same write");
    assert!(store.begin("b", "Checkout").is_none(), "nothing more");
}

#[test]
fn what_waits_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(STORE_FILE);
    let store = HeldStore::open(path.clone());
    item(&store, "b", 1);
    store.hold(
        "b",
        HeldKind::News,
        "Crew session c, pull request #12:\n- It was merged.".into(),
        Some("news:12".into()),
    );
    drop(store);
    let again = HeldStore::open(path.clone());
    assert_eq!(again.count("b"), 2);
    assert!(again.taken("b", "news:12"));
    let sending = again.begin("b", "Checkout").unwrap();
    drop(again);
    // On its way when the engine stopped: still on its way after.
    let after = HeldStore::open(path);
    assert_eq!(after.sending("b"), Some(sending));
    assert_eq!(after.count("b"), 0);
}

#[test]
fn a_key_is_held_once() {
    let dir = tempfile::tempdir().unwrap();
    let store = HeldStore::open(dir.path().join(STORE_FILE));
    assert!(store.hold(
        "b",
        HeldKind::Report,
        "Done".into(),
        Some("c\ndone@1".into())
    ));
    assert!(!store.hold(
        "b",
        HeldKind::Report,
        "Done".into(),
        Some("c\ndone@1".into())
    ));
    assert_eq!(store.count("b"), 1);
    // Delivered: the key stays taken, so the same report found again after a
    // restart doesn't go twice.
    let sending = store.begin("b", "Checkout").unwrap();
    store.finish("b", &sending.message_id);
    assert!(store.taken("b", "c\ndone@1"));
    assert!(!store.hold(
        "b",
        HeldKind::Report,
        "Done".into(),
        Some("c\ndone@1".into())
    ));
    assert!(!store.taken("other", "c\ndone@1"));
    // Once the sender saved the report as handled, the key goes.
    store.settled("b", &["c\ndone@1".into()]);
    assert!(!store.taken("b", "c\ndone@1"));
}

#[test]
fn the_message_lists_what_came_the_oldest_first() {
    let at = Utc::now();
    let items = [
        HeldItem {
            kind: HeldKind::Report,
            at,
            text: "Side chat \"Totals\" (c), chat c, finished its turn.".into(),
        },
        HeldItem {
            kind: HeldKind::News,
            at,
            text: "Crew session \"Totals\" (c), chat c, pull request #12:\n- It was merged.".into(),
        },
    ];
    let text = resume_message("Checkout", &items, 0);
    assert!(is_resume(&text), "{text}");
    assert!(text.contains("While Checkout was paused, 2 things came in. Oldest first:"));
    let report = text.find("finished its turn").unwrap();
    let news = text.find("It was merged").unwrap();
    assert!(report < news, "the oldest first");
    assert!(text.contains("\n\n---\n\n"));
    assert!(!text.contains("didn’t fit"));
    assert!(text.ends_with("If nothing does, reply briefly."));
    let one = resume_message("Checkout", &items[..1], 1);
    assert!(one.contains("1 thing came in"));
    assert!(one.contains("1 earlier one didn’t fit; every crew report is in reports/"));
    assert!(!is_resume("Ship it"));
    assert!(!is_resume(&format!("Ship it\n{RESUME_HEADER}")));
}

#[derive(Default)]
struct Mail {
    sent: Mutex<Vec<(String, String, String)>>,
    queued: Mutex<bool>,
    fail: Mutex<bool>,
    /// Message ids the session's commands hold.
    commands: Mutex<Vec<String>>,
}

impl ResumeMail for Mail {
    fn queued(&self, _: &str) -> bool {
        *lock(&self.queued)
    }

    fn send(&self, chat: &Chat, text: &str, message_id: &str) -> Result<(), String> {
        if *lock(&self.fail) {
            return Err("the session doc is busy".into());
        }
        lock(&self.sent).push((chat.id.clone(), text.to_owned(), message_id.to_owned()));
        lock(&self.commands).push(message_id.to_owned());
        Ok(())
    }

    fn sent(&self, _: &str, message_id: &str) -> bool {
        lock(&self.commands).iter().any(|id| id == message_id)
    }
}

/// Bug `b` ("Checkout") on device `d`, paused.
struct Rig {
    dir: tempfile::TempDir,
    workspace: WorkspaceHost,
    mail: Arc<Mail>,
    pause: HivePause,
}

impl Rig {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let workspace = WorkspaceHost::open(
            Arc::new(halterio_sync::DocsStore::open(dir.path().join("docs")).unwrap()),
            crate::workspace_host::WorkspaceHostConfig {
                device_id: "d".into(),
                device_name: "Test device".into(),
                platform: "macos".into(),
                org_id: "test-org".into(),
                user_id: "test-user".into(),
                edge: None,
                local_only: false,
            },
        )
        .unwrap();
        workspace
            .create_chat("b", None, Some("d"), None, Some("/tmp".into()))
            .unwrap();
        workspace.rename_chat("b", "Checkout").unwrap();
        workspace
            .set_hive_bug("b", halterio_proto::hive::Species::Ant, &[], &[])
            .unwrap();
        workspace.set_hive_paused("b", true).unwrap();
        let mail = Arc::new(Mail::default());
        let pause = HivePause::new(workspace.clone(), mail.clone(), dir.path());
        Self {
            dir,
            workspace,
            mail,
            pause,
        }
    }

    fn store(&self) -> Arc<HeldStore> {
        HeldStore::at(self.dir.path())
    }

    fn held(&self) -> u32 {
        halterio_proto::hive::bug(&self.workspace.hive_bugs(), "b").map_or(0, |bug| bug.held)
    }

    fn sent(&self) -> Vec<(String, String, String)> {
        lock(&self.mail.sent).clone()
    }
}

fn working(chat: &str) -> Session {
    Session {
        last_turn_outcome: None,
        terminal_activity: None,
        last_completed_turn: None,
        chat_id: chat.into(),
        device_id: "d".into(),
        status: SessionStatus::Working,
        started_at: None,
        updated_at: Utc::now(),
        running_subagents: 0,
        open_dialogs: Vec::new(),
    }
}

#[tokio::test]
async fn a_paused_bug_shows_its_count_and_gets_it_all_once_resumed() {
    let rig = Rig::new();
    let store = rig.store();
    item(&store, "b", 1);
    item(&store, "b", 2);
    assert!(!rig.pause.step(&[]), "nothing goes while paused");
    assert!(rig.sent().is_empty());
    assert_eq!(rig.held(), 2, "the row says how many wait");

    // Resumed while it runs a turn the person started: it waits for the end.
    rig.workspace.set_hive_paused("b", false).unwrap();
    assert!(rig.pause.step(&[working("b")]), "waits for the turn");
    assert!(rig.sent().is_empty());
    // And for a queued message.
    *lock(&rig.mail.queued) = true;
    assert!(rig.pause.step(&[]));
    assert!(rig.sent().is_empty());
    *lock(&rig.mail.queued) = false;

    assert!(!rig.pause.step(&[]));
    let sent = rig.sent();
    assert_eq!(sent.len(), 1, "one message");
    assert_eq!(sent[0].0, "b");
    assert!(is_resume(&sent[0].1));
    assert!(
        sent[0]
            .1
            .contains("While Checkout was paused, 2 things came in")
    );
    assert!(sent[0].1.find("Report 1").unwrap() < sent[0].1.find("Report 2").unwrap());
    assert_eq!(rig.held(), 0);
    assert_eq!(store.count("b"), 0);
    assert!(!rig.pause.step(&[]));
    assert_eq!(rig.sent().len(), 1, "never twice");
}

#[tokio::test]
async fn a_message_cut_off_by_a_restart_goes_once() {
    // Saved as on its way, and its Run queued, before the engine stopped:
    // the restart finds it in the commands and doesn't send it again.
    let rig = Rig::new();
    rig.workspace.set_hive_paused("b", false).unwrap();
    let store = rig.store();
    item(&store, "b", 1);
    let sending = store.begin("b", "Checkout").unwrap();
    lock(&rig.mail.commands).push(sending.message_id.clone());
    assert!(!rig.pause.step(&[]));
    assert!(rig.sent().is_empty(), "it went before the restart");
    assert_eq!(store.sending("b"), None);

    // Saved as on its way, but stopped before its Run was queued: it goes
    // now, with the id it was saved with.
    item(&store, "b", 2);
    let sending = store.begin("b", "Checkout").unwrap();
    assert!(!rig.pause.step(&[]));
    let sent = rig.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].2, sending.message_id);
    assert!(sent[0].1.contains("Report 2"));
    assert!(!rig.pause.step(&[]));
    assert_eq!(rig.sent().len(), 1);
}

#[tokio::test]
async fn a_failed_send_is_tried_again_with_the_same_message() {
    let rig = Rig::new();
    let store = rig.store();
    item(&store, "b", 1);
    rig.workspace.set_hive_paused("b", false).unwrap();
    *lock(&rig.mail.fail) = true;
    assert!(rig.pause.step(&[]), "still waits to go");
    // Held meanwhile: it waits for the next resume message.
    item(&store, "b", 2);
    *lock(&rig.mail.fail) = false;
    assert!(!rig.pause.step(&[]));
    let sent = rig.sent();
    assert!(sent[0].1.contains("Report 1") && !sent[0].1.contains("Report 2"));
    assert_eq!(sent.len(), 2, "then what came after, in its own");
    assert!(sent[1].1.contains("Report 2"));
}

#[tokio::test]
async fn out_of_the_hive_it_still_hears_and_archived_it_doesn_t() {
    let rig = Rig::new();
    let store = rig.store();
    item(&store, "b", 1);
    rig.pause.step(&[]);
    assert_eq!(rig.held(), 1);
    // Taken out of the Hive while paused: it isn't paused any more.
    rig.workspace.remove_hive_bug("b").unwrap();
    rig.pause.step(&[]);
    assert_eq!(rig.sent().len(), 1);

    // Back in, paused, then archived: what waited is dropped.
    rig.workspace
        .set_hive_bug("b", halterio_proto::hive::Species::Bee, &[], &[])
        .unwrap();
    rig.workspace.set_hive_paused("b", true).unwrap();
    item(&store, "b", 2);
    rig.pause.step(&[]);
    assert_eq!(rig.held(), 1);
    rig.workspace.set_chat_archived("b", true).unwrap();
    rig.pause.step(&[]);
    assert_eq!(store.count("b"), 0);
    assert_eq!(rig.held(), 0);
    rig.workspace.set_chat_archived("b", false).unwrap();
    rig.workspace.set_hive_paused("b", false).unwrap();
    rig.pause.step(&[]);
    assert_eq!(rig.sent().len(), 1, "nothing more");
}

/// H11 × H13: a settled bug whose conversation still leads keeps what its
/// conversations' crews sent while it was paused, and gets it on resume.
#[tokio::test]
async fn a_settled_bug_with_a_live_conversation_keeps_what_waits() {
    let rig = Rig::new();
    rig.workspace
        .create_chat("t", None, Some("d"), None, Some("/tmp".into()))
        .unwrap();
    rig.workspace.rename_chat("t", "Morning check").unwrap();
    rig.workspace.set_hive_thread("t", "b").unwrap();
    let store = rig.store();
    item(&store, "b", 1);
    rig.workspace.set_chat_archived("b", true).unwrap();
    rig.pause.step(&[]);
    assert_eq!(store.count("b"), 1, "its conversation still leads");
    assert_eq!(rig.held(), 1);

    rig.workspace.set_hive_paused("b", false).unwrap();
    assert!(!rig.pause.step(&[]));
    let sent = rig.sent();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].1.contains("Report 1"));

    // Its conversation settled too: nothing leads, so what waits goes.
    rig.workspace.set_chat_archived("t", true).unwrap();
    rig.workspace.set_hive_paused("b", true).unwrap();
    item(&store, "b", 2);
    rig.pause.step(&[]);
    assert_eq!(store.count("b"), 0);
}

/// H11 review: a message that didn't go before the bug was paused again
/// waits for the next resume; it starts no turn on a paused bug.
#[tokio::test]
async fn a_message_on_its_way_waits_while_the_bug_is_paused_again() {
    let rig = Rig::new();
    let store = rig.store();
    item(&store, "b", 1);
    rig.workspace.set_hive_paused("b", false).unwrap();
    *lock(&rig.mail.fail) = true;
    assert!(rig.pause.step(&[]), "still waits to go");
    assert!(store.sending("b").is_some());

    rig.workspace.set_hive_paused("b", true).unwrap();
    *lock(&rig.mail.fail) = false;
    item(&store, "b", 2);
    assert!(!rig.pause.step(&[]), "nothing to retry while paused");
    assert!(rig.sent().is_empty(), "no turn on a paused bug");
    assert_eq!(rig.held(), 2, "what is on its way counts as waiting");

    rig.workspace.set_hive_paused("b", false).unwrap();
    assert!(!rig.pause.step(&[]));
    let sent = rig.sent();
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert!(sent[0].1.contains("Report 1"));
    assert!(sent[1].1.contains("Report 2"));
    assert_eq!(rig.held(), 0);
}
