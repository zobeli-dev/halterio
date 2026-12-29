//! The Hive's bugs (docs/design/hive.md) in `preferences` rows:
//! `hive:<chatId>` holds `species`, `spaceIds`, `githubRepos`, `createdAt`,
//! `member`, `pullRequestNews` (absent means on) and `purpose` (H6,
//! [`purpose`]), `hue` (H18, [`face`]), `needsSnoozed` (H19, [`snooze`]), `tidyNotes` (H14, [`upkeep`]; absent means off), and for
//! a paused bug `paused` and its host's `held` count
//! (absent means running, nothing). One
//! row per session because field names can't carry an id, like the
//! notification levels. LWW, and any device may write them; leaving the Hive
//! writes `member: false` rather than deleting the row, and a write is stamped
//! after the row it replaces, so a later change from another device wins even
//! when clocks disagree.

use super::*;
use halterio_proto::hive::{
    HIVE_PREFIX, HiveBug, HiveNeeds, Species, clean_github_repos, clean_space_ids,
};

mod face;
mod outcome;
mod own_templates;
mod purpose;
mod snooze;
mod upkeep;

pub use snooze::NeedPutOff;

fn row_id(chat_id: &str) -> Result<String, DocError> {
    let id = format!("{HIVE_PREFIX}{chat_id}");
    if chat_id.is_empty()
        || id.len() > 256
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:@/-".contains(&b))
    {
        return Err(DocError::Schema("Invalid session ID".into()));
    }
    Ok(id)
}

fn parse(row: &RegistryRow, chat_id: &str) -> Option<HiveBug> {
    if row.fields.get("member").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let species = Species::parse(row.fields.get("species")?.as_str()?);
    let created_at = row
        .fields
        .get("createdAt")
        .and_then(Value::as_str)
        .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
        .map(|at| at.with_timezone(&Utc))?;
    // A list this build can't read costs the list, not the bug.
    let strings = |field: &str| {
        row.fields
            .get(field)
            .and_then(Value::as_array)
            .map(|ids| {
                ids.iter()
                    .filter_map(|id| id.as_str().map(str::to_owned))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    Some(HiveBug {
        session_id: chat_id.to_owned(),
        species,
        space_ids: strings("spaceIds"),
        github_repos: strings("githubRepos"),
        created_at,
        pull_request_news: row
            .fields
            .get("pullRequestNews")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        paused: row
            .fields
            .get("paused")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        held: row
            .fields
            .get("held")
            .and_then(Value::as_u64)
            .map_or(0, |held| u32::try_from(held).unwrap_or(u32::MAX)),
        purpose: row
            .fields
            .get("purpose")
            .and_then(Value::as_str)
            .and_then(halterio_proto::hive::clean_purpose),
        tidy_notes: row
            .fields
            .get("tidyNotes")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        hue: face::read(row),
        template: super::hive_template::read_id(row),
    })
}

impl RegistryDoc {
    /// Every bug, the oldest first. A bug's session may live on a paired
    /// computer, whose sessions this registry doesn't hold, so a row is not
    /// checked against the sessions here: a view lists the bugs whose session
    /// it knows.
    pub fn hive_bugs(&self) -> Vec<HiveBug> {
        let mut bugs: Vec<HiveBug> = self
            .overlay_rows(KIND_PREFERENCES)
            .iter()
            .filter_map(|row| parse(row, row.id.strip_prefix(HIVE_PREFIX)?))
            .collect();
        bugs.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.session_id.cmp(&b.session_id))
        });
        bugs
    }

    /// Put `chat_id` in the Hive, or change the bug it already is. A session
    /// that is already a bug keeps the day it joined. Only a top-level session
    /// can be one: a side chat belongs to its parent. (A session on a paired
    /// computer isn't in this registry; the view that sends this knows it.)
    pub fn set_hive_bug(
        &mut self,
        chat_id: &str,
        species: Species,
        space_ids: &[String],
        github_repos: &[String],
        now: DateTime<Utc>,
    ) -> Result<(), DocError> {
        let id = row_id(chat_id)?;
        let chat = self.chat(chat_id)?;
        if chat
            .as_ref()
            .is_some_and(|chat| chat.parent_chat_id.is_some())
        {
            return Err(DocError::Schema(
                "A side chat can’t join the Hive on its own".into(),
            ));
        }
        // H13: a conversation of a bug in the Hive leads from that bug's home.
        if let Some((_, bug)) = self.thread_of_member(chat_id) {
            let name = chat
                .as_ref()
                .map_or_else(|| "That session".to_owned(), super::hive_crew::named);
            return Err(DocError::Schema(format!(
                "{name} is a conversation of {bug}. It can’t be a bug of its own."
            )));
        }
        let own = chat.as_ref().and_then(|chat| chat.space_id.as_deref());
        let space_ids = clean_space_ids(space_ids, own);
        let github_repos = clean_github_repos(github_repos);
        let row = self.overlay_row(KIND_PREFERENCES, &id);
        let joined = row.as_ref().and_then(|row| parse(row, chat_id));
        let created_at = joined.as_ref().map_or(now, |bug| bug.created_at);
        // The person's latest word on this session: never stamp it at or
        // before the row it replaces, even when another device's clock runs
        // ahead.
        let seen = row.and_then(|row| row.max_clock().map(str::to_owned));
        self.observe_clock(seen.as_deref());
        let mut set = fields([
            ("member", json!(true)),
            ("species", json!(species.as_str())),
            ("spaceIds", json!(space_ids)),
            ("githubRepos", json!(github_repos)),
            ("createdAt", json!(created_at.to_rfc3339())),
        ]);
        // Joining again is a new bug: its switches start as a new one's.
        if joined.is_none() {
            set.insert("pullRequestNews".into(), json!(true));
            set.insert("paused".into(), json!(false));
            set.insert("purpose".into(), json!(""));
            set.insert("tidyNotes".into(), json!(false));
            set.insert("hue".into(), json!(-1));
            set.insert("needsSnoozed".into(), json!([]));
        }
        self.write(KIND_PREFERENCES, &id, OpKind::Upsert, set);
        Ok(())
    }

    /// Whether news about `chat_id`'s crew's pull requests wakes it (H4).
    /// Only this field is written, so an edit from another device (face,
    /// projects) and this switch don't undo each other. Nothing for a session
    /// that isn't in the Hive.
    pub fn set_hive_pull_request_news(&mut self, chat_id: &str, on: bool) -> Result<(), DocError> {
        let id = row_id(chat_id)?;
        let Some(row) = self
            .overlay_row(KIND_PREFERENCES, &id)
            .filter(|row| parse(row, chat_id).is_some())
        else {
            return Err(DocError::Schema("That session isn’t in the Hive".into()));
        };
        self.observe_clock(row.max_clock());
        self.write(
            KIND_PREFERENCES,
            &id,
            OpKind::Upsert,
            fields([("pullRequestNews", json!(on))]),
        );
        Ok(())
    }

    /// What needs the person, by bug, as their hosts published it from each
    /// digest: only bugs in the Hive with something listed.
    pub fn hive_needs(&self) -> Vec<HiveNeeds> {
        let mut needs: Vec<HiveNeeds> = self
            .overlay_rows(KIND_PREFERENCES)
            .iter()
            .filter_map(|row| {
                let chat_id = row.id.strip_prefix(HIVE_PREFIX)?;
                parse(row, chat_id)?;
                let items: Vec<String> = row
                    .fields
                    .get("needs")?
                    .as_array()?
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_owned))
                    .collect();
                // H13: which conversation listed each, beside it.
                let from: Vec<String> = row
                    .fields
                    .get("needsFrom")
                    .and_then(Value::as_array)
                    .map(|from| {
                        from.iter()
                            .map(|id| id.as_str().unwrap_or(chat_id).to_owned())
                            .collect()
                    })
                    .unwrap_or_default();
                let (items, from) =
                    halterio_proto::hive::clean_needs_from(&items, &from, chat_id);
                if items.is_empty() {
                    return None;
                }
                let from = if from.iter().all(|id| id == chat_id) {
                    Vec::new()
                } else {
                    from
                };
                let updated_at = row
                    .fields
                    .get("needsAt")
                    .and_then(Value::as_str)
                    .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
                    .map_or(DateTime::<Utc>::UNIX_EPOCH, |at| at.with_timezone(&Utc));
                Some(HiveNeeds {
                    session_id: chat_id.to_owned(),
                    items,
                    updated_at,
                    from,
                    snoozed: snooze::read(row),
                })
            })
            .collect();
        needs.sort_by(|a, b| a.session_id.cmp(&b.session_id));
        needs
    }

    /// Publish what `chat_id`'s digest says needs the person. Its host
    /// writes this when the digest changes; only these two fields, so a
    /// device editing the bug at the same time keeps its change. Nothing is
    /// written when the items are already these. True when it wrote.
    pub fn set_hive_needs(
        &mut self,
        chat_id: &str,
        items: &[String],
        now: DateTime<Utc>,
    ) -> Result<bool, DocError> {
        self.set_hive_needs_from(chat_id, items, &[], now)
    }

    /// [`Self::set_hive_needs`] with which of the bug's conversations listed
    /// each item (H13), beside `items`; empty when all are the bug's own.
    /// `needsFrom` is written with `needs`, always, so the two never
    /// disagree: `[]` when every item is the bug's own.
    pub fn set_hive_needs_from(
        &mut self,
        chat_id: &str,
        items: &[String],
        from: &[String],
        now: DateTime<Utc>,
    ) -> Result<bool, DocError> {
        let id = row_id(chat_id)?;
        let (items, from) = halterio_proto::hive::clean_needs_from(items, from, chat_id);
        let from: Vec<String> = if from.iter().all(|id| id == chat_id) {
            Vec::new()
        } else {
            from
        };
        let row = self.overlay_row(KIND_PREFERENCES, &id);
        let list = |field: &str| -> Vec<String> {
            row.as_ref()
                .and_then(|row| row.fields.get(field))
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default()
        };
        let (current, current_from) =
            halterio_proto::hive::clean_needs_from(&list("needs"), &list("needsFrom"), chat_id);
        let current_from: Vec<String> = if current_from.iter().all(|id| id == chat_id) {
            Vec::new()
        } else {
            current_from
        };
        if current == items && current_from == from {
            return Ok(false);
        }
        let snoozed = row.as_ref().map(snooze::read).unwrap_or_default();
        let seen = row.and_then(|row| row.max_clock().map(str::to_owned));
        self.observe_clock(seen.as_deref());
        let mut set = fields([
            ("needs", json!(items)),
            ("needsFrom", json!(from)),
            ("needsAt", json!(now.to_rfc3339())),
        ]);
        // H19: a line that left the list is no longer put off, so the same
        // words listed again ask again. Written only when it changes.
        let kept = halterio_proto::hive::clean_snoozed(&snoozed, &items, now.timestamp_millis());
        if kept != snoozed {
            set.insert("needsSnoozed".into(), json!(kept));
        }
        self.write(KIND_PREFERENCES, &id, OpKind::Upsert, set);
        Ok(true)
    }

    /// Take `chat_id` out of the Hive. Its session stays as it is. Its
    /// switches go back to a new bug's here too, not only on the next join:
    /// a v0.8.0 engine's join resets only `pullRequestNews`, so the pause,
    /// tidying and purpose would otherwise come back with the "new" bug.
    pub fn remove_hive_bug(&mut self, chat_id: &str) -> Result<(), DocError> {
        let id = row_id(chat_id)?;
        let Some(row) = self.overlay_row(KIND_PREFERENCES, &id) else {
            return Ok(());
        };
        self.observe_clock(row.max_clock());
        self.write(
            KIND_PREFERENCES,
            &id,
            OpKind::Upsert,
            fields([
                ("member", json!(false)),
                ("needs", json!([])),
                ("needsFrom", json!([])),
                ("paused", json!(false)),
                ("purpose", json!("")),
                ("tidyNotes", json!(false)),
                ("hue", json!(-1)),
                ("needsSnoozed", json!([])),
            ]),
        );
        Ok(())
    }

    /// Whether `chat_id`'s session is gone for good: its `chats` row is a
    /// tombstone and it isn't in Recently deleted (from where it may come
    /// back). Only then may its host drop the bug's home. A session this
    /// registry never held isn't gone: it may be another registry's.
    pub fn chat_gone_for_good(&self, chat_id: &str) -> bool {
        self.overlay_row_or_tombstone(KIND_CHATS, chat_id)
            .is_some_and(|row| row.deleted)
            && !self.is_trashed(chat_id)
    }
}

/// Pausing a bug (H11): `paused`, which any device writes, and `held`, the
/// count of what waits for it, which only its host writes.
impl RegistryDoc {
    /// Pause `chat_id`, or resume it. Only this field is written, so an edit
    /// from another device and this switch don't undo each other. Refused for
    /// a session that isn't in the Hive.
    pub fn set_hive_paused(&mut self, chat_id: &str, paused: bool) -> Result<(), DocError> {
        let id = row_id(chat_id)?;
        let Some(row) = self
            .overlay_row(KIND_PREFERENCES, &id)
            .filter(|row| parse(row, chat_id).is_some())
        else {
            return Err(DocError::Schema("That session isn’t in the Hive".into()));
        };
        self.observe_clock(row.max_clock());
        self.write(
            KIND_PREFERENCES,
            &id,
            OpKind::Upsert,
            fields([("paused", json!(paused))]),
        );
        Ok(())
    }

    /// Publish how many things wait for `chat_id` while it is paused. Its
    /// host writes this; only this field, and nothing when the count is
    /// already `held`. True when it wrote.
    pub fn set_hive_held(&mut self, chat_id: &str, held: u32) -> Result<bool, DocError> {
        let id = row_id(chat_id)?;
        let row = self.overlay_row(KIND_PREFERENCES, &id);
        let current = row
            .as_ref()
            .and_then(|row| row.fields.get("held"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        if current == u64::from(held) {
            return Ok(false);
        }
        let seen = row.and_then(|row| row.max_clock().map(str::to_owned));
        self.observe_clock(seen.as_deref());
        self.write(
            KIND_PREFERENCES,
            &id,
            OpKind::Upsert,
            fields([("held", json!(held))]),
        );
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_chat(id: &str) -> Chat {
        serde_json::from_value(json!({
            "id": id, "deviceId": "dev-a", "title": "t", "archived": false,
            "spaceId": "own", "createdAt": "2026-10-30T00:00:00Z",
        }))
        .unwrap()
    }

    fn ids(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| (*id).to_owned()).collect()
    }

    fn at(seconds: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000 + seconds, 0).unwrap()
    }

    #[test]
    fn a_session_is_gone_for_good_only_once_out_of_the_trash() {
        let mut doc = RegistryDoc::new("dev-a");
        doc.upsert_chat(&test_chat("c1")).unwrap();
        doc.upsert_chat(&test_chat("c2")).unwrap();
        assert!(!doc.chat_gone_for_good("c1"), "live");
        assert!(!doc.chat_gone_for_good("never-here"), "another registry's");

        doc.trash_chat("c1", None, 1_000).unwrap();
        assert!(!doc.chat_gone_for_good("c1"), "Recently deleted");
        doc.forget_trashed("c1");
        assert!(doc.chat_gone_for_good("c1"));

        doc.delete_chat("c2").unwrap();
        assert!(doc.chat_gone_for_good("c2"), "deleted at once");
    }

    #[test]
    fn a_bug_round_trips_and_keeps_the_day_it_joined() {
        let mut doc = RegistryDoc::new("dev-a");
        doc.upsert_chat(&test_chat("c1")).unwrap();
        doc.upsert_chat(&test_chat("c2")).unwrap();
        doc.set_hive_bug("c2", Species::Bee, &ids(&["web", "own", "web"]), &[], at(5))
            .unwrap();
        doc.set_hive_bug("c1", Species::Ant, &[], &[], at(9))
            .unwrap();
        let bugs = doc.hive_bugs();
        assert_eq!(
            bugs,
            [
                HiveBug {
                    session_id: "c2".into(),
                    species: Species::Bee,
                    space_ids: ids(&["web"]),
                    github_repos: vec![],
                    created_at: at(5),
                    pull_request_news: true,
                    paused: false,
                    held: 0,
                    purpose: None,
                    tidy_notes: false,
                    hue: None,
                    template: None,
                },
                HiveBug {
                    session_id: "c1".into(),
                    species: Species::Ant,
                    space_ids: vec![],
                    github_repos: vec![],
                    created_at: at(9),
                    pull_request_news: true,
                    paused: false,
                    held: 0,
                    purpose: None,
                    tidy_notes: false,
                    hue: None,
                    template: None,
                },
            ]
        );

        // A new face later: the bug keeps its place.
        doc.set_hive_bug("c2", Species::Mantis, &[], &[], at(60))
            .unwrap();
        let bugs = doc.hive_bugs();
        assert_eq!(bugs[0].session_id, "c2");
        assert_eq!(bugs[0].species, Species::Mantis);
        assert_eq!(bugs[0].created_at, at(5));
        assert!(bugs[0].space_ids.is_empty());

        let again = RegistryDoc::from_bytes(&doc.to_bytes().unwrap(), "dev-a").unwrap();
        assert_eq!(again.hive_bugs(), bugs);
        assert!(
            doc.set_hive_bug("bad id", Species::Ant, &[], &[], at(0))
                .is_err()
        );
    }

    #[test]
    fn leaving_and_joining_again() {
        let mut doc = RegistryDoc::new("dev-a");
        doc.upsert_chat(&test_chat("c1")).unwrap();
        doc.remove_hive_bug("c1").unwrap();
        doc.set_hive_bug("c1", Species::Spider, &[], &[], at(0))
            .unwrap();
        doc.remove_hive_bug("c1").unwrap();
        assert!(doc.hive_bugs().is_empty());
        // Joining again is a new bug: it goes to the end.
        doc.set_hive_bug("c1", Species::Moth, &[], &[], at(30))
            .unwrap();
        assert_eq!(doc.hive_bugs()[0].created_at, at(30));
        assert_eq!(doc.hive_bugs()[0].species, Species::Moth);
    }

    #[test]
    fn a_side_chat_cant_join_but_a_paired_computers_session_can() {
        let mut doc = RegistryDoc::new("dev-a");
        doc.upsert_chat(&test_chat("c1")).unwrap();
        let mut side = test_chat("side");
        side.parent_chat_id = Some("c1".into());
        doc.upsert_chat(&side).unwrap();
        assert!(
            doc.set_hive_bug("side", Species::Ant, &[], &[], at(0))
                .is_err()
        );

        // Not in this registry: a session on a paired computer.
        doc.set_hive_bug("on-a-peer", Species::Beetle, &ids(&["web"]), &[], at(0))
            .unwrap();
        assert_eq!(doc.hive_bugs().len(), 1);
        assert_eq!(doc.hive_bugs()[0].space_ids, ids(&["web"]));
    }

    #[test]
    fn github_repositories_ride_along_and_an_edit_replaces_them() {
        let mut doc = RegistryDoc::new("dev-a");
        doc.upsert_chat(&test_chat("c1")).unwrap();
        doc.set_hive_bug(
            "c1",
            Species::Ant,
            &ids(&["web"]),
            &ids(&["me/api", "ME/API", "nope"]),
            at(0),
        )
        .unwrap();
        let bug = doc.hive_bugs().remove(0);
        assert_eq!(bug.space_ids, ids(&["web"]));
        assert_eq!(bug.github_repos, ids(&["me/api"]));
        let again = RegistryDoc::from_bytes(&doc.to_bytes().unwrap(), "dev-a").unwrap();
        assert_eq!(again.hive_bugs(), [bug]);

        doc.set_hive_bug("c1", Species::Ant, &[], &[], at(9))
            .unwrap();
        assert!(doc.hive_bugs()[0].github_repos.is_empty());
    }

    #[test]
    fn pull_request_news_is_on_until_turned_off_and_an_edit_keeps_it() {
        let mut doc = RegistryDoc::new("dev-a");
        doc.upsert_chat(&test_chat("c1")).unwrap();
        assert!(
            doc.set_hive_pull_request_news("c1", false).is_err(),
            "not a bug yet"
        );
        doc.set_hive_bug("c1", Species::Ant, &[], &[], at(0))
            .unwrap();
        assert!(doc.hive_bugs()[0].pull_request_news);
        doc.set_hive_pull_request_news("c1", false).unwrap();
        assert!(!doc.hive_bugs()[0].pull_request_news);
        // A new face doesn't turn it back on.
        doc.set_hive_bug("c1", Species::Bee, &[], &[], at(9))
            .unwrap();
        let bug = doc.hive_bugs().remove(0);
        assert_eq!(bug.species, Species::Bee);
        assert!(!bug.pull_request_news);
        let again = RegistryDoc::from_bytes(&doc.to_bytes().unwrap(), "dev-a").unwrap();
        assert!(!again.hive_bugs()[0].pull_request_news);
        doc.set_hive_pull_request_news("c1", true).unwrap();
        assert!(doc.hive_bugs()[0].pull_request_news);
        doc.set_hive_pull_request_news("c1", false).unwrap();
        doc.remove_hive_bug("c1").unwrap();
        assert!(
            doc.set_hive_pull_request_news("c1", false).is_err(),
            "out of the Hive"
        );
        // Joining again starts with it on, as a new bug does.
        doc.set_hive_bug("c1", Species::Moth, &[], &[], at(30))
            .unwrap();
        assert!(doc.hive_bugs()[0].pull_request_news);
    }

    #[test]
    fn bugs_dont_show_up_as_other_preferences() {
        let mut doc = RegistryDoc::new("dev-a");
        doc.upsert_chat(&test_chat("c1")).unwrap();
        doc.set_hive_bug("c1", Species::Ant, &[], &[], at(0))
            .unwrap();
        assert!(doc.goals().is_empty());
        assert!(doc.notify_levels().is_empty());
        assert!(doc.limit_resume_preferences().sessions.is_empty());
    }

    #[test]
    fn a_bug_syncs_between_two_replicas() {
        let mut server = HashMap::new();
        let mut seq = 0;
        let mut laptop = RegistryDoc::new("laptop");
        let mut desktop = RegistryDoc::new("desktop");
        laptop.upsert_chat(&test_chat("c1")).unwrap();
        super::super::tests::server_round(&mut server, &mut seq, &mut [&mut laptop, &mut desktop]);

        laptop
            .set_hive_bug("c1", Species::Firefly, &ids(&["web"]), &[], at(0))
            .unwrap();
        super::super::tests::server_round(&mut server, &mut seq, &mut [&mut laptop, &mut desktop]);
        assert_eq!(desktop.hive_bugs(), laptop.hive_bugs());
        assert_eq!(desktop.hive_bugs().len(), 1);

        // The other device takes it out; the later write wins on both.
        desktop.remove_hive_bug("c1").unwrap();
        super::super::tests::server_round(&mut server, &mut seq, &mut [&mut laptop, &mut desktop]);
        assert!(laptop.hive_bugs().is_empty());
        assert!(desktop.hive_bugs().is_empty());
    }

    #[test]
    fn a_digest_s_needs_ride_on_the_row_and_an_edit_keeps_them() {
        let mut server = HashMap::new();
        let mut seq = 0;
        let mut host = RegistryDoc::new("host");
        let mut laptop = RegistryDoc::new("laptop");
        host.upsert_chat(&test_chat("c1")).unwrap();
        host.set_hive_bug("c1", Species::Ant, &[], &[], at(0))
            .unwrap();
        // Not a bug: its needs are kept but not listed.
        assert!(host.set_hive_needs("c2", &ids(&["x"]), at(1)).unwrap());
        assert!(host.hive_needs().is_empty());

        assert!(
            host.set_hive_needs("c1", &ids(&["- Pick a provider", "Nothing"]), at(2))
                .unwrap()
        );
        assert!(
            !host
                .set_hive_needs("c1", &ids(&["Pick a provider"]), at(3))
                .unwrap(),
            "the same items aren't written again"
        );
        super::super::tests::server_round(&mut server, &mut seq, &mut [&mut host, &mut laptop]);
        let needs = laptop.hive_needs();
        assert_eq!(needs.len(), 1);
        assert_eq!(needs[0].items, ids(&["Pick a provider"]));
        assert_eq!(needs[0].updated_at, at(2));

        // Another device edits the bug: the needs stay.
        laptop
            .set_hive_bug("c1", Species::Moth, &[], &[], at(4))
            .unwrap();
        super::super::tests::server_round(&mut server, &mut seq, &mut [&mut host, &mut laptop]);
        assert_eq!(host.hive_needs()[0].items, ids(&["Pick a provider"]));

        // Answered: the list empties, and the bug is listed no more.
        assert!(host.set_hive_needs("c1", &[], at(5)).unwrap());
        super::super::tests::server_round(&mut server, &mut seq, &mut [&mut host, &mut laptop]);
        assert!(laptop.hive_needs().is_empty());

        // Leaving the Hive clears them.
        host.set_hive_needs("c1", &ids(&["Again"]), at(6)).unwrap();
        host.remove_hive_bug("c1").unwrap();
        host.set_hive_bug("c1", Species::Ant, &[], &[], at(7))
            .unwrap();
        assert!(host.hive_needs().is_empty());
    }

    /// H13: the needs of several conversations, merged by the bug's host,
    /// say which conversation listed each; an all-own list writes none.
    #[test]
    fn needs_say_which_conversation_listed_them_and_an_edit_keeps_it() {
        let mut server = HashMap::new();
        let mut seq = 0;
        let mut host = RegistryDoc::new("host");
        let mut laptop = RegistryDoc::new("laptop");
        host.upsert_chat(&test_chat("c1")).unwrap();
        host.set_hive_bug("c1", Species::Ant, &[], &[], at(0))
            .unwrap();
        assert!(
            host.set_hive_needs_from(
                "c1",
                &ids(&["Pick a provider", "none", "Name the release"]),
                &ids(&["c1", "t1", "t1"]),
                at(1),
            )
            .unwrap()
        );
        assert!(
            !host
                .set_hive_needs_from(
                    "c1",
                    &ids(&["Pick a provider", "Name the release"]),
                    &ids(&["c1", "t1"]),
                    at(2),
                )
                .unwrap(),
            "the same items from the same conversations"
        );
        assert!(
            host.set_hive_needs_from(
                "c1",
                &ids(&["Pick a provider", "Name the release"]),
                &ids(&["c1", "t2"]),
                at(3),
            )
            .unwrap(),
            "the same words from another conversation are new"
        );
        super::super::tests::server_round(&mut server, &mut seq, &mut [&mut host, &mut laptop]);
        let needs = laptop.hive_needs().remove(0);
        assert_eq!(needs.items, ids(&["Pick a provider", "Name the release"]));
        assert_eq!(needs.from, ids(&["c1", "t2"]));
        assert_eq!(halterio_proto::hive::need_from(&needs, 1), "t2");

        // Another device edits the bug: both stay.
        laptop
            .set_hive_bug("c1", Species::Moth, &[], &[], at(4))
            .unwrap();
        super::super::tests::server_round(&mut server, &mut seq, &mut [&mut host, &mut laptop]);
        assert_eq!(host.hive_needs()[0].from, ids(&["c1", "t2"]));

        // All the bug's own again (an older host writes only `needs`, as
        // this does): no stale list is left beside the items.
        assert!(
            host.set_hive_needs("c1", &ids(&["Pick a provider", "Name the release"]), at(5))
                .unwrap()
        );
        assert!(host.hive_needs()[0].from.is_empty());
        host.set_hive_needs_from("c1", &ids(&["A"]), &ids(&["t1"]), at(6))
            .unwrap();
        host.remove_hive_bug("c1").unwrap();
        host.set_hive_bug("c1", Species::Ant, &[], &[], at(7))
            .unwrap();
        assert!(host.hive_needs().is_empty(), "leaving the Hive clears both");
    }

    #[test]
    fn a_pause_syncs_survives_an_edit_and_joining_again_ends_it() {
        let mut server = HashMap::new();
        let mut seq = 0;
        let mut laptop = RegistryDoc::new("laptop");
        let mut phone = RegistryDoc::new("phone");
        laptop.upsert_chat(&test_chat("c1")).unwrap();
        assert!(
            laptop.set_hive_paused("c1", true).is_err(),
            "not a bug yet"
        );
        laptop
            .set_hive_bug("c1", Species::Ant, &[], &[], at(0))
            .unwrap();
        assert!(!laptop.hive_bugs()[0].paused, "a new bug runs");
        super::super::tests::server_round(&mut server, &mut seq, &mut [&mut laptop, &mut phone]);

        // Paused on the phone: the laptop sees it.
        phone.set_hive_paused("c1", true).unwrap();
        super::super::tests::server_round(&mut server, &mut seq, &mut [&mut laptop, &mut phone]);
        assert!(laptop.hive_bugs()[0].paused);
        let again = RegistryDoc::from_bytes(&laptop.to_bytes().unwrap(), "laptop").unwrap();
        assert!(again.hive_bugs()[0].paused);

        // A new face from the laptop doesn't resume it.
        laptop
            .set_hive_bug("c1", Species::Bee, &[], &[], at(9))
            .unwrap();
        super::super::tests::server_round(&mut server, &mut seq, &mut [&mut laptop, &mut phone]);
        let bug = phone.hive_bugs().remove(0);
        assert_eq!(bug.species, Species::Bee);
        assert!(bug.paused);

        // Resumed, paused again, then out of the Hive: refused.
        laptop.set_hive_paused("c1", false).unwrap();
        assert!(!laptop.hive_bugs()[0].paused);
        laptop.set_hive_paused("c1", true).unwrap();
        laptop.remove_hive_bug("c1").unwrap();
        assert!(
            laptop.set_hive_paused("c1", false).is_err(),
            "out of the Hive"
        );
        // Joining again is a new bug: it runs.
        laptop
            .set_hive_bug("c1", Species::Moth, &[], &[], at(30))
            .unwrap();
        assert!(!laptop.hive_bugs()[0].paused);
    }

    /// A v0.8.0 engine joins again with only the fields it knows: the
    /// switches the leave reset stay reset.
    #[test]
    fn joining_again_from_an_older_build_starts_clean() {
        let mut doc = RegistryDoc::new("laptop");
        doc.upsert_chat(&test_chat("c1")).unwrap();
        doc.set_hive_bug("c1", Species::Ant, &[], &[], at(0))
            .unwrap();
        doc.set_hive_paused("c1", true).unwrap();
        doc.set_hive_tidy_notes("c1", true).unwrap();
        doc.set_hive_purpose("c1", "Keep checkout green").unwrap();
        doc.remove_hive_bug("c1").unwrap();
        // What v0.8.0's `set_hive_bug` writes for a session not in the Hive.
        let id = row_id("c1").unwrap();
        doc.write(
            KIND_PREFERENCES,
            &id,
            OpKind::Upsert,
            fields([
                ("member", json!(true)),
                ("species", json!("moth")),
                ("spaceIds", json!([])),
                ("githubRepos", json!([])),
                ("createdAt", json!(at(30).to_rfc3339())),
                ("pullRequestNews", json!(true)),
            ]),
        );
        let bug = doc.hive_bugs().remove(0);
        assert!(!bug.paused, "it runs");
        assert!(!bug.tidy_notes, "it doesn't tidy");
        assert_eq!(bug.purpose, None);
    }

    #[test]
    fn the_held_count_is_the_host_s_and_an_edit_keeps_it() {
        let mut server = HashMap::new();
        let mut seq = 0;
        let mut host = RegistryDoc::new("host");
        let mut laptop = RegistryDoc::new("laptop");
        host.upsert_chat(&test_chat("c1")).unwrap();
        host.set_hive_bug("c1", Species::Ant, &[], &[], at(0))
            .unwrap();
        host.set_hive_paused("c1", true).unwrap();
        assert!(!host.set_hive_held("c1", 0).unwrap(), "already 0");
        assert!(host.set_hive_held("c1", 3).unwrap());
        assert!(!host.set_hive_held("c1", 3).unwrap(), "the same count");
        super::super::tests::server_round(&mut server, &mut seq, &mut [&mut host, &mut laptop]);
        assert_eq!(laptop.hive_bugs()[0].held, 3);

        // Another device edits the bug and resumes it: the count stays
        // until the host delivers and writes it back.
        laptop
            .set_hive_bug("c1", Species::Moth, &[], &[], at(4))
            .unwrap();
        laptop.set_hive_paused("c1", false).unwrap();
        super::super::tests::server_round(&mut server, &mut seq, &mut [&mut host, &mut laptop]);
        let bug = host.hive_bugs().remove(0);
        assert_eq!((bug.species, bug.paused, bug.held), (Species::Moth, false, 3));
        assert!(host.set_hive_held("c1", 0).unwrap());
        super::super::tests::server_round(&mut server, &mut seq, &mut [&mut host, &mut laptop]);
        assert_eq!(laptop.hive_bugs()[0].held, 0);
    }
}
