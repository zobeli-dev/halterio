//! A bug's digest reaches the person (docs/design/hive.md §5): one desktop
//! banner when what a bug's digest says needs them gains something,
//! "Checkout: 2 need you", with the new item as its body.
//!
//! The bug's host publishes the digest's "Needs you" lines in the bug's row
//! (`halterio_doc::registry::hive`), so every desktop engine sees them and
//! decides here, beside the session banners (`crate::desktop_notify`):
//!
//! - what was there when this engine started is seeded silently, and so is
//!   a list published more than [`RECENT`] ago (a sync catching up);
//! - only a new item rings. An item that leaves, because the person answered
//!   it, never does, so answering doesn't ring the person who answered;
//! - a change waits [`SETTLE`] for the lead to finish rewriting, so one turn
//!   that rewrites the digest twice rings once, and an item that left again
//!   in that time rings not at all;
//! - not while the bug itself waits on the person's answer: that question
//!   rang already ("Waiting on your input");
//! - the bug's notification level applies as to a question ("Needs you only"
//!   lets it through, "Muted" doesn't), and "background only" holds it while
//!   the bug is open in a focused window;
//! - the run that rang it doesn't also ring "Run finished": the digest
//!   banner says more ([`HiveBanners::covers_done`]);
//! - an item's answers (H10, `halterio_proto::hive::need_line`) aren't in
//!   its banner, which can't carry buttons, and re-wording only them doesn't
//!   ring again.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use halterio_proto::hive::{HiveBug, HiveNeeds};

/// How long a change waits for the lead to finish rewriting its digest.
pub(crate) const SETTLE: Duration = Duration::from_secs(4);
/// A list published longer ago than this is old news.
const RECENT: chrono::Duration = chrono::Duration::minutes(10);
/// How long after its digest rang a bug's finished run stays quiet.
const COVERS_DONE_FOR: Duration = Duration::from_secs(30 * 60);

/// One banner that is due.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DigestBanner {
    pub chat_id: String,
    /// How many items its digest lists now.
    pub count: usize,
    /// The items that are new since it last rang, in the digest's order.
    pub new: Vec<String>,
    /// The run that wrote it finished already (and stayed quiet for it).
    pub run_done: bool,
    /// The sessions that listed the new items (H13: the bug's own or one of
    /// its conversations, `HiveNeeds::from`), the first item's first.
    pub from: Vec<String>,
}

impl DigestBanner {
    /// "Checkout: 2 need you".
    pub fn title(&self, name: &str) -> String {
        let need = if self.count == 1 { "needs" } else { "need" };
        format!("{name}: {} {need} you", self.count)
    }

    /// The new item, and how many more there are. A banner can't carry
    /// buttons, so it shows the item's words without its answers (H10).
    pub fn body(&self) -> String {
        let first = self
            .new
            .first()
            .map(|item| halterio_proto::hive::need_line(item).text)
            .unwrap_or_default();
        match self.new.len() {
            0 | 1 => first,
            n => format!("{first} (and {} more)", n - 1),
        }
    }
}

struct Pending {
    /// The items as they were before this change.
    before: Vec<String>,
    due: Instant,
    /// A finished run stayed quiet for it.
    run_done: bool,
    /// The sessions whose runs wrote the new items: their end is covered.
    by: Vec<String>,
}

#[derive(Default)]
pub(crate) struct HiveBanners {
    seeded: bool,
    /// Each bug's items as last seen.
    seen: HashMap<String, Vec<String>>,
    /// Which session listed each of a bug's items, beside `seen`.
    froms: HashMap<String, Vec<String>>,
    pending: HashMap<String, Pending>,
    /// When a digest last rang, under each session whose run wrote it.
    rang: HashMap<String, Instant>,
}

/// Items compare by their words, not their case or spacing, nor the answers
/// they offer (H10): offering other answers isn't a new need.
fn key(item: &str) -> String {
    halterio_proto::hive::need_line(item)
        .text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn new_items(now: &[String], before: &[String]) -> Vec<String> {
    let before: Vec<String> = before.iter().map(|item| key(item)).collect();
    now.iter()
        .filter(|item| !before.contains(&key(item)))
        .cloned()
        .collect()
}

/// The sessions that listed the items of `now` that aren't in `before`, each
/// once, in the items' order. `from` is beside `now`.
fn writers(now: &[String], from: &[String], before: &[String]) -> Vec<String> {
    let before: Vec<String> = before.iter().map(|item| key(item)).collect();
    let mut writers: Vec<String> = Vec::new();
    for (item, by) in now.iter().zip(from) {
        if !before.contains(&key(item)) && !writers.contains(by) {
            writers.push(by.clone());
        }
    }
    writers
}

impl HiveBanners {
    /// Take in what the bugs' digests say now. Returns when the next banner
    /// is due, if one may be.
    pub fn observe(
        &mut self,
        needs: &[HiveNeeds],
        bugs: &[HiveBug],
        now: Instant,
        wall: chrono::DateTime<chrono::Utc>,
    ) -> Option<Instant> {
        let current: HashMap<String, (Vec<String>, bool)> = needs
            .iter()
            .filter(|needs| halterio_proto::hive::bug(bugs, &needs.session_id).is_some())
            .map(|needs| {
                let recent = wall.signed_duration_since(needs.updated_at) < RECENT;
                (needs.session_id.clone(), (needs.items.clone(), recent))
            })
            .collect();
        self.froms = needs
            .iter()
            .filter(|needs| current.contains_key(&needs.session_id))
            .map(|needs| {
                let from = (0..needs.items.len())
                    .map(|ix| halterio_proto::hive::need_from(needs, ix).to_owned())
                    .collect();
                (needs.session_id.clone(), from)
            })
            .collect();
        if !self.seeded {
            self.seeded = true;
        } else {
            for (chat_id, (items, recent)) in &current {
                let before = self.seen.get(chat_id).cloned().unwrap_or_default();
                if !*recent || new_items(items, &before).is_empty() {
                    continue;
                }
                let from = self.froms.get(chat_id).map_or(&[][..], Vec::as_slice);
                let by = writers(items, from, &before);
                let pending = self.pending.entry(chat_id.clone()).or_insert(Pending {
                    before,
                    due: now,
                    run_done: false,
                    by: Vec::new(),
                });
                pending.due = now + SETTLE;
                for writer in by {
                    if !pending.by.contains(&writer) {
                        pending.by.push(writer);
                    }
                }
            }
        }
        self.seen = current
            .into_iter()
            .map(|(chat_id, (items, _))| (chat_id, items))
            .collect();
        self.next_due()
    }

    /// When the next banner is due.
    pub fn next_due(&self) -> Option<Instant> {
        self.pending.values().map(|pending| pending.due).min()
    }

    /// The banners due at `now`: each bug whose digest still lists something
    /// it didn't before the change.
    pub fn due(&mut self, now: Instant) -> Vec<DigestBanner> {
        let ready: Vec<String> = self
            .pending
            .iter()
            .filter(|(_, pending)| pending.due <= now)
            .map(|(chat_id, _)| chat_id.clone())
            .collect();
        let mut banners = Vec::new();
        for chat_id in ready {
            let Some(pending) = self.pending.remove(&chat_id) else {
                continue;
            };
            let items = self.seen.get(&chat_id).cloned().unwrap_or_default();
            let new = new_items(&items, &pending.before);
            if new.is_empty() {
                continue;
            }
            let from = self.froms.get(&chat_id).map_or(&[][..], Vec::as_slice);
            let from = writers(&items, from, &pending.before);
            banners.push(DigestBanner {
                chat_id,
                count: items.len(),
                new,
                run_done: pending.run_done,
                from,
            });
        }
        banners.sort_by(|a, b| a.chat_id.cmp(&b.chat_id));
        banners
    }

    /// `banner` was posted. Unless its run has finished already, the end of
    /// the run of each session that wrote it stays quiet.
    pub fn rang(&mut self, banner: &DigestBanner, now: Instant) {
        if !banner.run_done {
            for writer in &banner.from {
                self.rang.insert(writer.clone(), now);
            }
        }
    }

    /// Whether a finished run of `chat_id` stays quiet: a digest it wrote
    /// rang during it, or is about to. Taken once. `chat_id` is the session
    /// that ran: a bug's own, or one of its conversations (H13).
    pub fn covers_done(&mut self, chat_id: &str, now: Instant) -> bool {
        if let Some(pending) = self
            .pending
            .values_mut()
            .find(|pending| pending.by.iter().any(|by| by == chat_id))
        {
            pending.run_done = true;
            return true;
        }
        self.rang
            .remove(chat_id)
            .is_some_and(|at| now.saturating_duration_since(at) < COVERS_DONE_FOR)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::hive::Species;

    fn bug(id: &str) -> HiveBug {
        HiveBug {
            session_id: id.into(),
            species: Species::Ant,
            space_ids: vec![],
            github_repos: vec![],
            created_at: chrono::Utc::now(),
            pull_request_news: true,
            paused: false,
            held: 0,
            purpose: None,
            tidy_notes: false,
            hue: None,
            template: None,
        }
    }

    fn needs(id: &str, items: &[&str], at: chrono::DateTime<chrono::Utc>) -> HiveNeeds {
        HiveNeeds {
            session_id: id.into(),
            items: items.iter().map(|item| (*item).to_owned()).collect(),
            updated_at: at,
            from: Vec::new(),
            snoozed: Vec::new(),
        }
    }

    #[test]
    fn a_new_item_rings_once_after_the_lead_settles() {
        let wall = chrono::Utc::now();
        let t0 = Instant::now();
        let bugs = [bug("b1"), bug("b2")];
        let mut banners = HiveBanners::default();
        // What was there at start is seeded silently.
        assert_eq!(
            banners.observe(&[needs("b1", &["Old"], wall)], &bugs, t0, wall),
            None
        );

        let due = banners
            .observe(
                &[needs("b1", &["Old", "Pick a provider"], wall)],
                &bugs,
                t0,
                wall,
            )
            .unwrap();
        assert_eq!(due, t0 + SETTLE);
        assert!(banners.due(t0).is_empty(), "it waits for the lead");
        // A second rewrite in the same turn: one banner, later.
        let t1 = t0 + Duration::from_secs(1);
        let due = banners
            .observe(
                &[needs(
                    "b1",
                    &["old", "Pick a provider", "Approve #412"],
                    wall,
                )],
                &bugs,
                t1,
                wall,
            )
            .unwrap();
        assert_eq!(due, t1 + SETTLE);
        assert!(banners.covers_done("b1", t1), "the run's Done waits for it");
        let rung = banners.due(due);
        assert_eq!(
            rung,
            [DigestBanner {
                chat_id: "b1".into(),
                count: 3,
                new: vec!["Pick a provider".into(), "Approve #412".into()],
                run_done: true,
                from: vec!["b1".into()],
            }]
        );
        assert_eq!(rung[0].title("Checkout"), "Checkout: 3 need you");
        assert_eq!(rung[0].body(), "Pick a provider (and 1 more)");
        assert!(banners.due(due + SETTLE).is_empty(), "once");
        assert_eq!(banners.next_due(), None);

        // Its run ended while it waited: the next run isn't kept quiet.
        banners.rang(&rung[0], due);
        assert!(!banners.covers_done("b1", due));

        // A banner that rang mid-run keeps that run's end quiet, once.
        banners.observe(
            &[needs(
                "b1",
                &["Old", "Pick a provider", "Approve #412", "C"],
                wall,
            )],
            &bugs,
            due,
            wall,
        );
        let rung = banners.due(due + SETTLE);
        assert!(!rung[0].run_done);
        banners.rang(&rung[0], due + SETTLE);
        assert!(banners.covers_done("b1", due + SETTLE));
        assert!(!banners.covers_done("b1", due + SETTLE), "taken once");
    }

    #[test]
    fn answering_never_rings() {
        let wall = chrono::Utc::now();
        let t0 = Instant::now();
        let bugs = [bug("b1")];
        let mut banners = HiveBanners::default();
        banners.observe(&[needs("b1", &["A", "B"], wall)], &bugs, t0, wall);
        // The person answered A: the lead takes it out.
        assert_eq!(
            banners.observe(&[needs("b1", &["B"], wall)], &bugs, t0, wall),
            None
        );
        // Everything answered: the bug's list is gone.
        assert_eq!(banners.observe(&[], &bugs, t0, wall), None);
        assert!(banners.due(t0 + SETTLE).is_empty());
        assert!(!banners.covers_done("b1", t0));
    }

    #[test]
    fn an_item_that_leaves_before_it_settles_rings_not_at_all() {
        let wall = chrono::Utc::now();
        let t0 = Instant::now();
        let bugs = [bug("b1")];
        let mut banners = HiveBanners::default();
        banners.observe(&[], &bugs, t0, wall);
        banners.observe(&[needs("b1", &["A"], wall)], &bugs, t0, wall);
        banners.observe(&[], &bugs, t0, wall);
        assert!(banners.due(t0 + SETTLE).is_empty());
        assert_eq!(banners.next_due(), None);
    }

    #[test]
    fn old_news_and_sessions_outside_the_hive_stay_quiet() {
        let wall = chrono::Utc::now();
        let t0 = Instant::now();
        let mut banners = HiveBanners::default();
        banners.observe(&[], &[bug("b1")], t0, wall);
        // A sync catching up with a list from an hour ago.
        let old = wall - chrono::Duration::hours(1);
        assert_eq!(
            banners.observe(&[needs("b1", &["A"], old)], &[bug("b1")], t0, wall),
            None
        );
        // Not a bug (left the Hive).
        assert_eq!(
            banners.observe(&[needs("b2", &["A"], wall)], &[bug("b1")], t0, wall),
            None
        );
        // A bug seen for the first time after the start rings for what it lists.
        assert!(
            banners
                .observe(&[needs("b3", &["A"], wall)], &[bug("b3")], t0, wall)
                .is_some()
        );
        assert_eq!(banners.due(t0 + SETTLE).len(), 1);
    }

    #[test]
    fn an_item_s_answers_are_not_a_new_need_and_not_in_its_banner() {
        let wall = chrono::Utc::now();
        let t0 = Instant::now();
        let bugs = [bug("b1")];
        let mut banners = HiveBanners::default();
        banners.observe(&[], &bugs, t0, wall);
        let asked = "Ship it behind a flag? [Behind a flag | To everyone]";
        banners.observe(&[needs("b1", &[asked], wall)], &bugs, t0, wall);
        let rung = banners.due(t0 + SETTLE);
        assert_eq!(rung.len(), 1);
        assert_eq!(rung[0].body(), "Ship it behind a flag?");
        // The lead offers other answers to the same question: no banner.
        let t1 = t0 + SETTLE;
        assert_eq!(
            banners.observe(
                &[needs(
                    "b1",
                    &["Ship it behind a flag? [Flag | Everyone | Not yet]"],
                    wall
                )],
                &bugs,
                t1,
                wall,
            ),
            None
        );
        assert!(banners.due(t1 + SETTLE).is_empty());
        // Plain text in brackets is still the item's words.
        let banner = DigestBanner {
            chat_id: "b".into(),
            count: 2,
            new: vec!["Review the spec [draft]".into(), "B".into()],
            run_done: false,
            from: Vec::new(),
        };
        assert_eq!(banner.body(), "Review the spec [draft] (and 1 more)");
    }

    /// H13: a line one of the bug's conversations listed covers that
    /// conversation's finished run, not the bug's own.
    #[test]
    fn a_conversation_s_line_covers_the_conversation_s_run() {
        let wall = chrono::Utc::now();
        let t0 = Instant::now();
        let bugs = [bug("b1")];
        let mut banners = HiveBanners::default();
        banners.observe(&[needs("b1", &["Old"], wall)], &bugs, t0, wall);
        let mut listed = needs("b1", &["Old", "Name the release"], wall);
        listed.from = vec!["b1".into(), "t1".into()];
        banners.observe(&[listed.clone()], &bugs, t0, wall);
        assert!(!banners.covers_done("b1", t0), "the bug's own run didn't write it");
        assert!(banners.covers_done("t1", t0), "the conversation's did");
        let rung = banners.due(t0 + SETTLE);
        assert_eq!(rung.len(), 1);
        assert_eq!(rung[0].chat_id, "b1");
        assert_eq!(rung[0].from, ["t1"], "only the new line's writer");
        assert!(rung[0].run_done);

        // Rung mid-run: the conversation's end stays quiet, the bug's doesn't.
        listed.items.push("Approve #412".into());
        listed.from.push("t1".into());
        banners.observe(&[listed], &bugs, t0 + SETTLE, wall);
        let rung = banners.due(t0 + SETTLE * 2);
        banners.rang(&rung[0], t0 + SETTLE * 2);
        assert!(!banners.covers_done("b1", t0 + SETTLE * 2));
        assert!(banners.covers_done("t1", t0 + SETTLE * 2));
    }

    #[test]
    fn one_need_reads_singular() {
        let banner = DigestBanner {
            chat_id: "b".into(),
            count: 1,
            new: vec!["Pick a provider".into()],
            run_done: false,
            from: Vec::new(),
        };
        assert_eq!(banner.title("Checkout"), "Checkout: 1 needs you");
        assert_eq!(banner.body(), "Pick a provider");
    }
}
