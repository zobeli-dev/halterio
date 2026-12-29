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
//!   ring again;
//! - a line the person put off or let go (H19) neither rings nor counts. One
//!   whose time is up rings once; one they brought back themselves doesn't;
//! - what the bug's outcome waits on the person for (H20) counts and rings
//!   like a line, before the digest's, once for each thing it asks.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use chrono::{DateTime, NaiveDate, Utc};
use halterio_proto::hive::{HiveBug, HiveNeeds, HiveOutcome, OutcomeAsk, need_key};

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

/// Something that needs the person: a line of the digest, or what the bug's
/// outcome asks.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Line {
    /// What tells it from another ([`need_key`], [`ask_key`]).
    key: String,
    text: String,
    /// The session that listed it, when a run did.
    from: Option<String>,
    /// It may ring: it isn't old news.
    recent: bool,
}

/// One thing an outcome asks: the same words again (another value measured)
/// aren't another one, and the same ask after an answer is.
fn ask_key(outcome: &HiveOutcome, ask: OutcomeAsk) -> String {
    let which = match ask {
        OutcomeAsk::ApproveMeasure | OutcomeAsk::SetGoal => String::new(),
        OutcomeAsk::BudgetSpent => format!("{:?}{:?}", outcome.week, outcome.budget()),
        OutcomeAsk::Reached => format!("{:?}", outcome.target),
        OutcomeAsk::MeasureFailing => format!("{:?}", outcome.points.last().map(|last| last.at)),
    };
    format!("{ASK}{}:{ask:?}:{which}", outcome.id)
}

/// How an [`ask_key`] starts: no [`need_key`] holds a line break.
const ASK: &str = "\noutcome:";

fn ask(outcome: &HiveOutcome, today: NaiveDate, wall: DateTime<Utc>) -> Option<Line> {
    let ask = outcome.ask(today)?;
    let since = match ask {
        OutcomeAsk::ApproveMeasure => Some(outcome.proposed_at),
        OutcomeAsk::SetGoal | OutcomeAsk::Reached => outcome.points.last().map(|last| last.at),
        OutcomeAsk::BudgetSpent | OutcomeAsk::MeasureFailing => None,
    };
    Some(Line {
        key: ask_key(outcome, ask),
        text: outcome.ask_line(today)?,
        // The bug's run proposed it; the rest its host found by itself.
        from: (ask == OutcomeAsk::ApproveMeasure).then(|| outcome.session_id.clone()),
        recent: since.is_none_or(|at| wall.signed_duration_since(at) < RECENT),
    })
}

struct Pending {
    /// The keys of the lines there were before this change.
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
    /// Each bug's lines as last seen.
    seen: HashMap<String, Vec<Line>>,
    /// The keys of each bug's lines that were put off when last seen.
    hidden: HashMap<String, HashSet<String>>,
    /// What outcomes asked already, though it may have left since.
    asked: HashSet<String>,
    /// When the next line that was put off comes back.
    returns: Option<Instant>,
    pending: HashMap<String, Pending>,
    /// When a digest last rang, under each session whose run wrote it.
    rang: HashMap<String, Instant>,
}

/// The lines of `now` that aren't in `before`.
fn new_lines<'a>(now: &'a [Line], before: &[String]) -> Vec<&'a Line> {
    now.iter()
        .filter(|line| !before.contains(&line.key))
        .collect()
}

/// The sessions that listed `lines`, each once, in the lines' order.
fn writers(lines: &[&Line]) -> Vec<String> {
    let mut writers: Vec<String> = Vec::new();
    for by in lines.iter().filter_map(|line| line.from.as_ref()) {
        if !writers.contains(by) {
            writers.push(by.clone());
        }
    }
    writers
}

impl HiveBanners {
    /// The digest's lines that ask for the person now; the keys of the ones
    /// put off go to `hidden`.
    fn digest_lines(
        &self,
        needs: &HiveNeeds,
        hidden: &mut HashSet<String>,
        wall: DateTime<Utc>,
    ) -> Vec<Line> {
        let now_ms = wall.timestamp_millis();
        let was_hidden = self.hidden.get(&needs.session_id);
        let listed = wall.signed_duration_since(needs.updated_at) < RECENT;
        let mut lines = Vec::new();
        for (ix, item) in needs.items.iter().enumerate() {
            let key = need_key(item);
            if needs.is_hidden(item, now_ms) {
                hidden.insert(key);
                continue;
            }
            let hidden_before = was_hidden.is_some_and(|hidden| hidden.contains(&key));
            let back_at = needs
                .snoozed
                .iter()
                .find(|snooze| snooze.item == key)
                .and_then(|snooze| snooze.until_ms);
            let recent = match back_at {
                // Its time is up: news however old the list is, and however
                // late this computer woke, when it was seen waiting here.
                Some(at) => hidden_before || now_ms - at < RECENT.num_milliseconds(),
                // The person brought it back themselves.
                None => listed && !hidden_before,
            };
            lines.push(Line {
                key,
                text: item.clone(),
                from: Some(halterio_proto::hive::need_from(needs, ix).to_owned()),
                recent,
            });
        }
        lines
    }

    /// Take in what the bugs' digests and outcomes say now. Returns when to
    /// look again: a banner is due, or a line that was put off comes back.
    pub fn observe_all(
        &mut self,
        needs: &[HiveNeeds],
        outcomes: &[HiveOutcome],
        bugs: &[HiveBug],
        now: Instant,
        wall: DateTime<Utc>,
        today: NaiveDate,
    ) -> Option<Instant> {
        let mut hidden: HashMap<String, HashSet<String>> = HashMap::new();
        let mut current: HashMap<String, Vec<Line>> = HashMap::new();
        for bug in bugs {
            let id = &bug.session_id;
            let mut lines: Vec<Line> = outcomes
                .iter()
                .find(|outcome| outcome.session_id == *id)
                .and_then(|outcome| ask(outcome, today, wall))
                .into_iter()
                .collect();
            if let Some(needs) = needs.iter().find(|needs| needs.session_id == *id) {
                let put_off = hidden.entry(id.clone()).or_default();
                lines.extend(self.digest_lines(needs, put_off, wall));
            }
            if !lines.is_empty() {
                current.insert(id.clone(), lines);
            }
        }
        let now_ms = wall.timestamp_millis();
        self.returns = needs
            .iter()
            .filter(|needs| hidden.contains_key(&needs.session_id))
            .filter_map(|needs| needs.next_return(now_ms))
            .min()
            .and_then(|at| now.checked_add(Duration::from_millis((at - now_ms).unsigned_abs())));
        self.hidden = hidden;
        if !self.seeded {
            self.seeded = true;
            self.asked = asks_of(current.values().flatten());
        } else {
            for (chat_id, lines) in &current {
                // What may not ring counts as there before.
                let old: Vec<String> = lines
                    .iter()
                    .filter(|line| !line.recent || self.asked.contains(&line.key))
                    .map(|line| line.key.clone())
                    .collect();
                if let Some(pending) = self.pending.get_mut(chat_id) {
                    let seen = self.seen.get(chat_id).map_or(&[][..], Vec::as_slice);
                    // Except what is waiting to ring already: a list that
                    // grows old in those seconds is still this change.
                    pending.before.extend(
                        old.iter()
                            .filter(|key| !seen.iter().any(|line| line.key == **key))
                            .cloned(),
                    );
                }
                self.asked
                    .extend(old.iter().filter(|key| key.starts_with(ASK)).cloned());
                let mut before = old;
                before.extend(
                    self.seen
                        .get(chat_id)
                        .into_iter()
                        .flatten()
                        .map(|line| line.key.clone()),
                );
                let new = new_lines(lines, &before);
                if new.is_empty() {
                    continue;
                }
                let by = writers(&new);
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
        self.seen = current;
        self.next_due()
    }

    /// When the next banner is due, or a line that was put off comes back.
    pub fn next_due(&self) -> Option<Instant> {
        self.pending
            .values()
            .map(|pending| pending.due)
            .chain(self.returns)
            .min()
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
            let lines = self.seen.get(&chat_id).map_or(&[][..], Vec::as_slice);
            let new = new_lines(lines, &pending.before);
            if new.is_empty() {
                continue;
            }
            self.asked.extend(asks_of(new.iter().copied()));
            banners.push(DigestBanner {
                chat_id,
                count: lines.len(),
                from: writers(&new),
                new: new.into_iter().map(|line| line.text.clone()).collect(),
                run_done: pending.run_done,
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

/// The keys of `lines` that outcomes ask.
fn asks_of<'a>(lines: impl Iterator<Item = &'a Line>) -> HashSet<String> {
    lines
        .filter(|line| line.key.starts_with(ASK))
        .map(|line| line.key.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::hive::{NeedSnooze, OutcomeProposal, OutcomeStatus, Species};

    impl HiveBanners {
        /// Bugs without outcomes.
        fn observe(
            &mut self,
            needs: &[HiveNeeds],
            bugs: &[HiveBug],
            now: Instant,
            wall: DateTime<Utc>,
        ) -> Option<Instant> {
            self.observe_all(needs, &[], bugs, now, wall, wall.date_naive())
        }
    }

    #[test]
    fn a_line_put_off_stays_quiet_and_rings_once_when_it_comes_back() {
        let wall = Utc::now();
        let t0 = Instant::now();
        let bugs = [bug("b1")];
        let mut banners = HiveBanners::default();
        // The list is from this morning: only the return is news.
        let mut listed = needs("b1", &["Merge #4", "Name it"], wall - chrono::Duration::hours(5));
        banners.observe(&[listed.clone()], &bugs, t0, wall);
        let hour = chrono::Duration::hours(1);
        listed.snoozed = vec![
            NeedSnooze { item: need_key("Merge #4"), until_ms: Some((wall + hour).timestamp_millis()) },
            NeedSnooze { item: need_key("Name it"), until_ms: None },
        ];
        let back = banners.observe(&[listed.clone()], &bugs, t0, wall).unwrap();
        assert!(back > t0 + Duration::from_secs(3500), "it looks again when the line is back");
        assert!(banners.due(t0 + SETTLE).is_empty());

        // The computer slept past it: late, and still once.
        let later = wall + hour + chrono::Duration::minutes(40);
        let t1 = t0 + Duration::from_secs(100 * 60);
        let due = banners.observe(&[listed.clone()], &bugs, t1, later).unwrap();
        let rung = banners.due(due);
        assert_eq!(rung.len(), 1);
        assert_eq!((rung[0].count, rung[0].body().as_str()), (1, "Merge #4"));
        assert_eq!(banners.observe(&[listed.clone()], &bugs, due, later), None);
        assert!(banners.due(due + SETTLE).is_empty(), "once");

        // Brought back by the person: they know.
        listed.snoozed.clear();
        listed.updated_at = later;
        assert_eq!(banners.observe(&[listed], &bugs, due, later), None);
    }

    #[test]
    fn what_an_outcome_asks_rings_once_each() {
        let wall = Utc::now();
        let today = wall.date_naive();
        let t0 = Instant::now();
        let bugs = [bug("b1")];
        let proposal: OutcomeProposal = serde_json::from_value(serde_json::json!({
            "title": "Flaky failures", "better": "lower", "command": "echo 8",
        }))
        .unwrap();
        let mut outcome = proposal.into_outcome("b1", "o1".into(), wall);
        let mut banners = HiveBanners::default();
        banners.observe(&[needs("b1", &["Old"], wall)], &bugs, t0, wall);
        let mut look = |outcome: &HiveOutcome, at: Instant| {
            let all = [outcome.clone()];
            let list = [needs("b1", &["Old"], wall)];
            banners
                .observe_all(&list, &all, &bugs, at, wall, today)
                .map(|due| banners.due(due))
                .unwrap_or_default()
        };
        let rung = look(&outcome, t0);
        assert_eq!(rung.len(), 1);
        assert_eq!(rung[0].count, 2, "it counts with the digest's lines");
        assert!(rung[0].body().starts_with("Track “Flaky failures”?"));
        assert_eq!(rung[0].from, ["b1"]);
        // Measured, twice: one ask, whatever the value.
        outcome.status = OutcomeStatus::Tracking;
        assert!(look(&outcome, t0).is_empty());
        outcome.record(8.0, wall);
        let rung = look(&outcome, t0);
        assert_eq!(rung.len(), 1);
        assert!(rung[0].from.is_empty(), "no run wrote it, so none is covered");
        outcome.record(7.0, wall);
        assert!(look(&outcome, t0).is_empty());
        // Failing, then measured again: the goal was asked for already.
        outcome.failures = 3;
        assert_eq!(look(&outcome, t0).len(), 1);
        outcome.failures = 0;
        assert!(look(&outcome, t0).is_empty());

        // There when the engine starts: quiet, and later too.
        let mut fresh = HiveBanners::default();
        let all = [outcome.clone()];
        fresh.observe_all(&[], &all, &bugs, t0, wall, today);
        assert_eq!(fresh.observe_all(&[], &[], &bugs, t0, wall, today), None);
        assert_eq!(fresh.observe_all(&[], &all, &bugs, t0, wall, today), None);
    }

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
