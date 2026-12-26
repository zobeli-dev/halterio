//! A bug's crew (docs/design/hive.md §7, H4): taking a session that already
//! exists into a bug's crew, and releasing one.
//!
//! The crew is the sessions that name the bug in `parentChatId`, so adopting
//! one sets that field on its `chats` row and releasing one clears it. It is
//! one LWW field like the title, so any device of the account may write it
//! and the session's host picks it up when its next turn starts: the
//! `report_result` tool and the parent's routing header follow the row.
//! Everything that already reads the parent (reports that wake the lead, the
//! crew rows, the Overview, the bug's rollup) follows too.
//!
//! What Capy refuses, refused here, each with a sentence the person can act
//! on: a crew session can't be a bug or another chat's side chat, belongs to
//! one crew at a time, and must be in one of the bug's projects. Halterio
//! adds two of its own: a session working toward a goal (a side chat can't
//! have one), and one whose own side chats would end up deeper than this
//! device lets side chats go.

use super::*;
use halterio_proto::hive::bug as hive_bug;

/// Why a session can't join or leave a crew: a sentence for the person, or
/// a failure to read or write the registry.
#[derive(Debug)]
pub enum CrewError {
    Refused(String),
    Doc(DocError),
}

impl From<DocError> for CrewError {
    fn from(error: DocError) -> Self {
        Self::Doc(error)
    }
}

impl std::fmt::Display for CrewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(why) => f.write_str(why),
            Self::Doc(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for CrewError {}

fn refused<T>(why: impl Into<String>) -> Result<T, CrewError> {
    Err(CrewError::Refused(why.into()))
}

/// A session's name in a sentence: its title in curly quotes.
pub(super) fn named(chat: &Chat) -> String {
    let title = chat
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .map_or_else(
            || format!("Session {}", chat.id.get(..8).unwrap_or(&chat.id)),
            |title| title.lines().next().unwrap_or(title).to_owned(),
        );
    format!("\u{201c}{title}\u{201d}")
}

fn levels(n: usize) -> String {
    if n == 1 {
        "1 level".to_owned()
    } else {
        format!("{n} levels")
    }
}

/// How many levels of `root`'s side chats that aren't settled hang under it:
/// 0 with none, 1 with side chats only, 2 with side chats of side chats.
fn live_height(root: &str, chats: &[Chat]) -> usize {
    let mut height = 0;
    let mut frontier = vec![root.to_owned()];
    let mut seen = vec![root.to_owned()];
    while !frontier.is_empty() {
        let next: Vec<String> = chats
            .iter()
            .filter(|chat| {
                !chat.archived
                    && chat
                        .parent_chat_id
                        .as_deref()
                        .is_some_and(|parent| frontier.iter().any(|f| f == parent))
                    && !seen.contains(&chat.id)
            })
            .map(|chat| chat.id.clone())
            .collect();
        if next.is_empty() {
            break;
        }
        height += 1;
        seen.extend(next.iter().cloned());
        frontier = next;
    }
    height
}

impl RegistryDoc {
    /// Take `chat_id` into the crew of the bug `bug_id`. `max_depth` is how
    /// deep side chats may go on the device doing it
    /// (`orchestration.maxDepth`). `Ok(false)` when it already is in that
    /// crew.
    pub fn adopt_into_crew(
        &mut self,
        chat_id: &str,
        bug_id: &str,
        max_depth: usize,
    ) -> Result<bool, CrewError> {
        let bugs = self.hive_bugs();
        let Some(bug_chat) = self.chat(bug_id)? else {
            return refused("That bug’s session isn’t on any of your computers.");
        };
        let bug_name = named(&bug_chat);
        let Some(bug) = hive_bug(&bugs, bug_id).cloned() else {
            return refused(format!("{bug_name} isn’t in the Hive."));
        };
        if !bug_chat.is_top_level() {
            return refused(format!(
                "{bug_name} is a side chat, so it can’t lead a crew."
            ));
        }
        let Some(chat) = self.chat(chat_id)? else {
            return refused(
                "That session isn’t on any of your computers. A session on a paired computer can’t join a crew.",
            );
        };
        let name = named(&chat);
        if chat_id == bug_id {
            return refused(format!("{name} can’t be in its own crew."));
        }
        if hive_bug(&bugs, chat_id).is_some() {
            return refused(format!(
                "{name} is a bug in the Hive. Take it out of the Hive first."
            ));
        }
        if halterio_proto::voice::is_orchestrator_chat(chat_id) {
            return refused(format!("{name} can’t join a crew."));
        }
        // H13: a conversation of a bug leads from its bug's home.
        if let Some((_, bug)) = self.thread_of_member(chat_id) {
            return refused(format!(
                "{name} is a conversation of {bug}, so it can’t join a crew."
            ));
        }
        match chat.parent_chat_id.as_deref() {
            Some(parent) if parent == bug_id => return Ok(false),
            Some(parent) => {
                let parent_name = self
                    .chat(parent)?
                    .map_or_else(|| "another session".to_owned(), |chat| named(&chat));
                return if hive_bug(&bugs, parent).is_some() {
                    refused(format!(
                        "{name} is in {parent_name}’s crew. Release it from that crew first."
                    ))
                } else {
                    refused(format!(
                        "{name} is a side chat of {parent_name}, so it stays with it."
                    ))
                };
            }
            None => {}
        }
        if let Some(goal) = self.goal(chat_id)
            && goal.status != halterio_proto::goals::GoalStatus::Achieved
        {
            return refused(format!(
                "{name} is working toward a goal. Clear its goal first: a crew session takes its work from its lead."
            ));
        }
        self.check_crew_project(&chat, &name, &bug_chat, &bug_name, &bug)?;
        let chats = self.read_chats()?;
        let height = live_height(chat_id, &chats);
        if height > 0 && height + 1 > max_depth {
            return refused(format!(
                "{name} has side chats of its own, and side chats on this computer go at most {} deep (Settings → General → Side chats). Settle its side chats first, or allow deeper ones.",
                levels(max_depth)
            ));
        }
        self.write_parent(chat_id, json!(bug_id));
        Ok(true)
    }

    /// The session must work in one of the bug's projects: its own, one it
    /// lists, another checkout of the same repository, or a GitHub
    /// repository it lists.
    fn check_crew_project(
        &self,
        chat: &Chat,
        name: &str,
        bug_chat: &Chat,
        bug_name: &str,
        bug: &halterio_proto::hive::HiveBug,
    ) -> Result<(), CrewError> {
        let Some(space_id) = chat.space_id.as_deref() else {
            return refused(format!(
                "{name} isn’t in a project, and a crew session works in one of its bug’s projects."
            ));
        };
        let space = self.space(space_id)?;
        let bug_space_ids: Vec<&str> = bug_chat
            .space_id
            .as_deref()
            .into_iter()
            .chain(bug.space_ids.iter().map(String::as_str))
            .collect();
        if bug_space_ids.contains(&space_id) {
            return Ok(());
        }
        let bug_spaces: Vec<Space> = bug_space_ids
            .iter()
            .filter_map(|id| self.space(id).ok().flatten())
            .collect();
        if let Some(space) = &space {
            let same_repository = space.repository_id.as_deref().is_some_and(|repo| {
                bug_spaces
                    .iter()
                    .any(|other| other.repository_id.as_deref() == Some(repo))
            });
            let same_github = space.github_repo.as_deref().is_some_and(|repo| {
                bug.github_repos
                    .iter()
                    .map(String::as_str)
                    .chain(bug_spaces.iter().filter_map(|s| s.github_repo.as_deref()))
                    .any(|other| other.eq_ignore_ascii_case(repo))
            });
            if same_repository || same_github {
                return Ok(());
            }
        }
        let project = space.as_ref().map_or_else(
            || "its project".to_owned(),
            |space| format!("\u{201c}{}\u{201d}", space.display_name()),
        );
        refused(format!(
            "{name} is in {project}, and {bug_name} doesn’t work there. Add the project to {bug_name} first (Edit… on the bug)."
        ))
    }

    /// Set `chat_id`'s parent, stamped after every write its row holds: the
    /// person's latest word on it wins on every device, even when another
    /// device's clock runs ahead.
    fn write_parent(&mut self, chat_id: &str, parent: Value) {
        let seen = self
            .overlay_row(KIND_CHATS, chat_id)
            .and_then(|row| row.max_clock().map(str::to_owned));
        self.observe_clock(seen.as_deref());
        self.write(
            KIND_CHATS,
            chat_id,
            OpKind::Update,
            fields([("parentChatId", parent)]),
        );
    }

    /// Release `chat_id` from its crew: it becomes a top-level session again,
    /// with its history and pull requests. With `bug_id`, only from that
    /// bug's crew. `Ok(false)` when it isn't in a crew.
    pub fn release_from_crew(
        &mut self,
        chat_id: &str,
        bug_id: Option<&str>,
    ) -> Result<bool, CrewError> {
        let Some(chat) = self.chat(chat_id)? else {
            return refused("That session isn’t on any of your computers.");
        };
        let name = named(&chat);
        let Some(parent) = chat.parent_chat_id.clone() else {
            return Ok(false);
        };
        // H13: a crew session a conversation of the bug started is the
        // bug's crew too.
        let parent_bug = self
            .thread_of_member(&parent)
            .map_or_else(|| parent.clone(), |(bug, _)| bug);
        if let Some(bug_id) = bug_id
            && parent_bug != bug_id
        {
            return refused(format!("{name} isn’t in your crew."));
        }
        if hive_bug(&self.hive_bugs(), &parent_bug).is_none() {
            let parent_name = self
                .chat(&parent)?
                .map_or_else(|| "another session".to_owned(), |chat| named(&chat));
            return refused(format!(
                "{name} is a side chat of {parent_name}, not a crew session, so it stays with it."
            ));
        }
        self.write_parent(chat_id, Value::Null);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::hive::Species;

    fn chat(id: &str, title: &str, space: Option<&str>, parent: Option<&str>) -> Chat {
        serde_json::from_value(json!({
            "id": id, "deviceId": "dev-a", "title": title, "archived": false,
            "spaceId": space, "parentChatId": parent,
            "createdAt": "2026-11-18T00:00:00Z",
        }))
        .unwrap()
    }

    fn space(id: &str, path: &str, repo: Option<&str>, github: Option<&str>) -> Space {
        serde_json::from_value(json!({
            "id": id, "deviceId": "dev-a", "path": path,
            "repositoryId": repo, "githubRepo": github,
            "createdAt": "2026-11-18T00:00:00Z",
        }))
        .unwrap()
    }

    fn at() -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000, 0).unwrap()
    }

    /// A bug "Lead" in `app`, also working in `web` and `me/docs`, and a few
    /// sessions around it.
    fn hive() -> RegistryDoc {
        let mut doc = RegistryDoc::new("dev-a");
        doc.upsert_space(&space("app", "/code/app", Some("commit:a"), Some("me/app")))
            .unwrap();
        doc.upsert_space(&space("app-2", "/other/app", Some("commit:a"), None))
            .unwrap();
        doc.upsert_space(&space("web", "/code/web", None, None))
            .unwrap();
        doc.upsert_space(&space("docs", "/code/docs", None, Some("Me/Docs")))
            .unwrap();
        doc.upsert_space(&space("lab", "/code/lab", None, None))
            .unwrap();
        doc.upsert_chat(&chat("lead", "Lead", Some("app"), None))
            .unwrap();
        doc.upsert_chat(&chat("other", "Other", Some("app"), None))
            .unwrap();
        doc.set_hive_bug(
            "lead",
            Species::Bee,
            &["web".into()],
            &["me/docs".into()],
            at(),
        )
        .unwrap();
        doc.set_hive_bug("other", Species::Ant, &[], &[], at())
            .unwrap();
        doc
    }

    fn refusal(result: Result<bool, CrewError>) -> String {
        match result {
            Err(CrewError::Refused(why)) => why,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[test]
    fn a_session_joins_a_crew_and_is_released_with_its_history() {
        let mut doc = hive();
        doc.upsert_chat(&chat("s1", "Fix login", Some("app"), None))
            .unwrap();
        assert!(doc.adopt_into_crew("s1", "lead", 1).unwrap());
        assert_eq!(
            doc.chat("s1").unwrap().unwrap().parent_chat_id.as_deref(),
            Some("lead")
        );
        // Again: nothing to do.
        assert!(!doc.adopt_into_crew("s1", "lead", 1).unwrap());
        // Another bug can't take it while it is in this crew.
        assert_eq!(
            refusal(doc.adopt_into_crew("s1", "other", 1)),
            "“Fix login” is in “Lead”’s crew. Release it from that crew first."
        );
        // Only its own bug may release it when one is named.
        assert_eq!(
            refusal(doc.release_from_crew("s1", Some("other"))),
            "“Fix login” isn’t in your crew."
        );
        assert!(doc.release_from_crew("s1", Some("lead")).unwrap());
        let released = doc.chat("s1").unwrap().unwrap();
        assert!(released.parent_chat_id.is_none());
        assert_eq!(released.title.as_deref(), Some("Fix login"));
        assert!(!doc.release_from_crew("s1", None).unwrap());
        // And it can join another crew now.
        assert!(doc.adopt_into_crew("s1", "other", 1).unwrap());
    }

    #[test]
    fn a_crew_session_must_be_in_one_of_the_bugs_projects() {
        let mut doc = hive();
        for (id, space) in [
            ("own", "app"),
            ("listed", "web"),
            ("same-repo", "app-2"),
            ("github", "docs"),
        ] {
            doc.upsert_chat(&chat(id, id, Some(space), None)).unwrap();
            assert!(doc.adopt_into_crew(id, "lead", 1).unwrap(), "{id}");
        }
        doc.upsert_chat(&chat("lab", "Try", Some("lab"), None))
            .unwrap();
        assert_eq!(
            refusal(doc.adopt_into_crew("lab", "lead", 1)),
            "“Try” is in “lab”, and “Lead” doesn’t work there. Add the project to “Lead” first (Edit… on the bug)."
        );
        doc.upsert_chat(&chat("loose", "Loose", None, None))
            .unwrap();
        assert!(refusal(doc.adopt_into_crew("loose", "lead", 1)).contains("isn’t in a project"));
    }

    #[test]
    fn what_capy_refuses_is_refused() {
        let mut doc = hive();
        // A bug can't be crew, nor its own.
        assert_eq!(
            refusal(doc.adopt_into_crew("other", "lead", 1)),
            "“Other” is a bug in the Hive. Take it out of the Hive first."
        );
        assert!(refusal(doc.adopt_into_crew("lead", "lead", 1)).contains("its own crew"));
        // A side chat stays with the chat that started it.
        doc.upsert_chat(&chat("plain", "Plain", Some("app"), None))
            .unwrap();
        doc.upsert_chat(&chat("side", "Side", Some("app"), Some("plain")))
            .unwrap();
        assert_eq!(
            refusal(doc.adopt_into_crew("side", "lead", 1)),
            "“Side” is a side chat of “Plain”, so it stays with it."
        );
        // Releasing a side chat that isn't crew is refused too.
        assert!(refusal(doc.release_from_crew("side", None)).contains("not a crew session"));
        // Only a bug leads a crew.
        assert_eq!(
            refusal(doc.adopt_into_crew("plain", "side", 1)),
            "“Side” isn’t in the Hive."
        );
        // Not a session this registry knows.
        assert!(refusal(doc.adopt_into_crew("elsewhere", "lead", 1)).contains("paired computer"));
    }

    #[test]
    fn side_chats_of_its_own_must_fit_the_depth() {
        let mut doc = hive();
        doc.upsert_chat(&chat("busy", "Busy", Some("app"), None))
            .unwrap();
        doc.upsert_chat(&chat("helper", "Helper", Some("app"), Some("busy")))
            .unwrap();
        assert!(
            refusal(doc.adopt_into_crew("busy", "lead", 1))
                .contains("side chats on this computer go at most 1 level deep")
        );
        // Deeper side chats allowed: fine.
        assert!(doc.adopt_into_crew("busy", "lead", 2).unwrap());
        doc.release_from_crew("busy", None).unwrap();
        // Settled side chats don't count.
        doc.set_chat_archived("helper", true).unwrap();
        assert!(doc.adopt_into_crew("busy", "lead", 1).unwrap());
    }

    #[test]
    fn a_session_with_a_goal_is_refused_until_it_is_cleared() {
        let mut doc = hive();
        doc.upsert_chat(&chat("goal", "Goal", Some("app"), None))
            .unwrap();
        let mut goal = halterio_proto::goals::SessionGoal::new("goal", "Ship it", None, None, at());
        doc.put_goal(&goal).unwrap();
        assert!(refusal(doc.adopt_into_crew("goal", "lead", 1)).contains("working toward a goal"));
        // Achieved: nothing left to work toward.
        goal.status = halterio_proto::goals::GoalStatus::Achieved;
        doc.put_goal(&goal).unwrap();
        assert!(doc.adopt_into_crew("goal", "lead", 1).unwrap());
    }

    #[test]
    fn adopting_syncs_and_a_later_release_wins() {
        let mut server = HashMap::new();
        let mut seq = 0;
        let mut laptop = hive();
        laptop
            .upsert_chat(&chat("s1", "Fix login", Some("app"), None))
            .unwrap();
        let mut desktop = RegistryDoc::new("desktop");
        super::super::tests::server_round(&mut server, &mut seq, &mut [&mut laptop, &mut desktop]);

        laptop.adopt_into_crew("s1", "lead", 1).unwrap();
        super::super::tests::server_round(&mut server, &mut seq, &mut [&mut laptop, &mut desktop]);
        assert_eq!(
            desktop
                .chat("s1")
                .unwrap()
                .unwrap()
                .parent_chat_id
                .as_deref(),
            Some("lead")
        );
        desktop.release_from_crew("s1", None).unwrap();
        super::super::tests::server_round(&mut server, &mut seq, &mut [&mut laptop, &mut desktop]);
        assert!(laptop.chat("s1").unwrap().unwrap().parent_chat_id.is_none());
    }
}
