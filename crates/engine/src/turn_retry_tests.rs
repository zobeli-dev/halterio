//! The retry book's state machine (IM20): backoff, the limit, cancel by a
//! message and by Stop, one pending retry per session, and a restart with a
//! retry pending.

use super::*;
use chrono::TimeZone;

const CHAT: &str = "chat-1";

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 14, 12, 0, 0).unwrap()
}

fn open(dir: &Path) -> (Arc<Book>, watch::Sender<SidebarPreferencesState>) {
    let (tx, rx) = watch::channel(SidebarPreferencesState::default());
    (Book::open(dir, rx), tx)
}

fn failed(message: &str) -> TurnEnd {
    TurnEnd {
        message_id: Some(message.into()),
        attachments: vec![],
        cause: Some(TransientCause::Overloaded),
    }
}

fn finished(message: &str) -> TurnEnd {
    TurnEnd {
        message_id: Some(message.into()),
        attachments: vec![],
        cause: None,
    }
}

fn end(book: &Book, turn: TurnEnd, at: DateTime<Utc>) {
    book.turn_ended(CHAT, HarnessId::ClaudeCode, turn, true, || false, at);
}

/// Claim the retry and fail it again, as the run loop would.
fn retry_and_fail(book: &Book, at: DateTime<Utc>) {
    let claimed = book.begin_retry(CHAT, false, at).expect("a retry to send");
    assert!(book.may_start(CHAT, claimed.claim));
    end(book, failed("m1"), at);
}

#[test]
fn the_waits_grow_10_30_90_and_then_the_failure_stands() {
    let dir = tempfile::tempdir().unwrap();
    let (book, _prefs) = open(dir.path());
    let t = now();
    end(&book, failed("m1"), t);
    let row = book.row(CHAT).unwrap();
    assert_eq!(row.state, TurnRetryState::Waiting);
    assert_eq!(row.attempt, 1);
    assert_eq!(row.due_at, Some(t + chrono::Duration::seconds(10)));
    assert!(book.holds_queue(CHAT), "the queue waits behind a retry");

    retry_and_fail(&book, t);
    let row = book.row(CHAT).unwrap();
    assert_eq!((row.state, row.attempt), (TurnRetryState::Waiting, 2));
    assert_eq!(row.due_at, Some(t + chrono::Duration::seconds(30)));

    retry_and_fail(&book, t);
    let row = book.row(CHAT).unwrap();
    assert_eq!((row.state, row.attempt), (TurnRetryState::Waiting, 3));
    assert_eq!(row.due_at, Some(t + chrono::Duration::seconds(90)));

    retry_and_fail(&book, t);
    let row = book.row(CHAT).unwrap();
    assert_eq!(row.state, TurnRetryState::GaveUp);
    assert_eq!(row.attempt, MAX_RETRIES, "says how many retries it made");
    assert_eq!(row.due_at, None);
    assert!(
        !book.holds_queue(CHAT),
        "a failure that stands holds nothing"
    );
    assert!(
        book.begin_retry(CHAT, false, t).is_none(),
        "nothing more goes out on its own"
    );
}

#[test]
fn a_retry_that_finishes_leaves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (book, _prefs) = open(dir.path());
    end(&book, failed("m1"), now());
    let claimed = book.begin_retry(CHAT, false, now()).unwrap();
    assert_eq!(claimed.message_id, "m1");
    assert_eq!(claimed.cause, TransientCause::Overloaded);
    assert_eq!(
        book.row(CHAT).map(|row| row.state),
        Some(TurnRetryState::Retrying)
    );
    assert!(
        book.holds_queue(CHAT),
        "the queue waits for the retried turn"
    );
    assert!(book.may_start(CHAT, claimed.claim));
    end(&book, finished("m1"), now());
    assert_eq!(book.row(CHAT), None);
    assert!(!book.holds_queue(CHAT));
    assert!(!book.keeps(CHAT));
}

#[test]
fn a_message_from_the_person_takes_the_session_over() {
    let dir = tempfile::tempdir().unwrap();
    let (book, _prefs) = open(dir.path());
    end(&book, failed("m1"), now());
    // The retry's own message doesn't take it.
    assert!(!book.take(CHAT, Some("m1")));
    assert!(book.take(CHAT, Some("m2")));
    assert_eq!(book.row(CHAT), None, "the row goes at once");
    assert!(book.holds_queue(CHAT), "until the new message's run exists");
    assert!(book.begin_retry(CHAT, false, now()).is_none());
    assert!(!book.cancel(CHAT), "Cancel is past it");
    book.release_taken(CHAT);
    assert!(!book.keeps(CHAT));
    assert!(!book.holds_queue(CHAT));
}

#[test]
fn a_message_landing_between_the_claim_and_the_run_wins() {
    let dir = tempfile::tempdir().unwrap();
    let (book, _prefs) = open(dir.path());
    end(&book, failed("m1"), now());
    let claimed = book.begin_retry(CHAT, false, now()).unwrap();
    assert!(book.take(CHAT, Some("m2")));
    assert!(
        !book.may_start(CHAT, claimed.claim),
        "the retry doesn't start"
    );
}

#[test]
fn stop_ends_a_waiting_retry_and_says_whether_a_run_was_under_way() {
    let dir = tempfile::tempdir().unwrap();
    let (book, _prefs) = open(dir.path());
    end(&book, failed("m1"), now());
    assert_eq!(book.forget(CHAT), EndedWait::Wait);
    assert!(!book.keeps(CHAT));

    end(&book, failed("m1"), now());
    let claimed = book.begin_retry(CHAT, false, now()).unwrap();
    assert!(book.may_start(CHAT, claimed.claim));
    assert!(!book.cancel(CHAT), "a run exists: that's Stop's");
    assert_eq!(book.forget(CHAT), EndedWait::Started);
    assert_eq!(book.forget(CHAT), EndedWait::Nothing);
}

#[test]
fn a_turn_the_person_stopped_or_a_switched_off_account_gets_no_retry() {
    let dir = tempfile::tempdir().unwrap();
    let (book, _prefs) = open(dir.path());
    book.turn_ended(CHAT, HarnessId::Codex, failed("m1"), true, || true, now());
    assert!(!book.keeps(CHAT));
    book.turn_ended(CHAT, HarnessId::Codex, failed("m1"), false, || false, now());
    assert!(!book.keeps(CHAT));
    // A turn with no message to send again (a native command).
    book.turn_ended(
        CHAT,
        HarnessId::Codex,
        TurnEnd {
            message_id: None,
            attachments: vec![],
            cause: Some(TransientCause::Connection),
        },
        true,
        || false,
        now(),
    );
    assert!(!book.keeps(CHAT));
}

#[test]
fn one_retry_per_session_and_a_new_message_starts_its_own_count() {
    let dir = tempfile::tempdir().unwrap();
    let (book, _prefs) = open(dir.path());
    end(&book, failed("m1"), now());
    retry_and_fail(&book, now());
    assert_eq!(book.row(CHAT).unwrap().attempt, 2);
    // Another message's turn failing replaces the entry, from one.
    end(&book, failed("m2"), now());
    let row = book.row(CHAT).unwrap();
    assert_eq!(row.attempt, 1);
    assert_eq!(book.chats(), vec![CHAT.to_owned()]);
    // A second claim while one is out: nothing.
    let _claimed = book.begin_retry(CHAT, false, now()).unwrap();
    assert!(book.begin_retry(CHAT, true, now()).is_none());
}

#[test]
fn cancel_and_retry_now() {
    let dir = tempfile::tempdir().unwrap();
    let (book, _prefs) = open(dir.path());
    end(&book, failed("m1"), now());
    assert!(book.cancel(CHAT));
    assert!(!book.keeps(CHAT));
    assert!(!book.cancel(CHAT));

    // Retry now after giving up: a fresh round of three.
    end(&book, failed("m1"), now());
    for _ in 0..MAX_RETRIES {
        retry_and_fail(&book, now());
    }
    assert_eq!(book.row(CHAT).unwrap().state, TurnRetryState::GaveUp);
    let claimed = book.begin_retry(CHAT, true, now()).expect("the person may");
    assert!(book.may_start(CHAT, claimed.claim));
    end(&book, failed("m1"), now());
    let row = book.row(CHAT).unwrap();
    assert_eq!((row.state, row.attempt), (TurnRetryState::Waiting, 1));
}

#[test]
fn a_retry_that_cannot_start_stands_as_a_failure() {
    let dir = tempfile::tempdir().unwrap();
    let (book, _prefs) = open(dir.path());
    end(&book, failed("m1"), now());
    let claimed = book.begin_retry(CHAT, false, now()).unwrap();
    book.fail(CHAT, Some(claimed.claim + 1));
    assert_eq!(
        book.row(CHAT).unwrap().state,
        TurnRetryState::Retrying,
        "another send's failure isn't this one's"
    );
    book.fail(CHAT, Some(claimed.claim));
    assert_eq!(book.row(CHAT).unwrap().state, TurnRetryState::GaveUp);
    assert!(!book.holds_queue(CHAT));
}

#[test]
fn a_claim_put_back_waits_again() {
    let dir = tempfile::tempdir().unwrap();
    let (book, _prefs) = open(dir.path());
    end(&book, failed("m1"), now());
    let claimed = book.begin_retry(CHAT, false, now()).unwrap();
    book.put_back(CHAT, claimed.claim);
    let row = book.row(CHAT).unwrap();
    assert_eq!((row.state, row.attempt), (TurnRetryState::Waiting, 1));
}

#[test]
fn a_pending_retry_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let t = Utc::now();
    {
        let (book, _prefs) = open(dir.path());
        book.turn_ended(CHAT, HarnessId::Codex, failed("m1"), true, || false, t);
        book.turn_ended("chat-2", HarnessId::Codex, failed("m2"), true, || false, t);
        book.begin_retry("chat-2", false, t).unwrap();
    }
    let (book, _prefs) = open(dir.path());
    let row = book.row(CHAT).unwrap();
    assert_eq!((row.state, row.attempt), (TurnRetryState::Waiting, 1));
    assert_eq!(row.due_at.unwrap().timestamp(), (t + delay(1)).timestamp());
    // One under way when the engine went down is the boot's recovery to
    // revive; its grace starts now.
    assert_eq!(book.row("chat-2").unwrap().state, TurnRetryState::Retrying);
    assert!(book.holds_queue("chat-2"));
}

#[test]
fn a_retry_long_overdue_at_boot_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (book, _prefs) = open(dir.path());
        let long_ago = Utc::now() - chrono::Duration::hours(13);
        book.turn_ended(
            CHAT,
            HarnessId::Codex,
            failed("m1"),
            true,
            || false,
            long_ago,
        );
    }
    let (book, _prefs) = open(dir.path());
    assert!(!book.keeps(CHAT));
}

#[test]
fn switching_off_drops_the_retries_not_yet_sent() {
    let dir = tempfile::tempdir().unwrap();
    let (book, prefs) = open(dir.path());
    end(&book, failed("m1"), now());
    book.turn_ended(
        "chat-2",
        HarnessId::Codex,
        failed("m2"),
        true,
        || false,
        now(),
    );
    book.begin_retry("chat-2", false, now()).unwrap();
    prefs.send_modify(|prefs| prefs.turn_retry.on = false);
    assert!(!book.on());
    assert_eq!(book.forget_waiting(), vec![CHAT.to_owned()]);
    assert!(!book.keeps(CHAT));
    assert!(book.keeps("chat-2"), "one under way runs its course");
}

#[test]
fn the_continuation_is_marked_as_halterios_and_carries_the_request() {
    let prompt = continuation_prompt(TransientCause::Connection, "fix the parser");
    assert!(prompt.starts_with("(Sent by Halterio, not the user.)"));
    assert!(prompt.contains("the connection to the provider dropped"));
    assert!(prompt.contains("check before repeating it"));
    assert!(prompt.ends_with("<request>\nfix the parser\n</request>"));
}
