//! What a bug says needs the person (docs/design/hive.md §5–§6): the "Needs
//! you" lines of its digest, which its host publishes in the bug's row
//! (`SidebarPreferencesState::hive_needs`), and the crew sessions that wait
//! on an answer or failed. The Overview lists them, the bug's row counts
//! them, and the app's attention (Next needs you, the app icon's count)
//! takes in a bug whose digest lists something.
//!
//! One thing is said once: a digest line that names a crew session stands
//! for it. The line keeps the lead's words and opens that session; the
//! session isn't listed again.
//!
//! A line may end with two or three answers in brackets (H10,
//! `halterio_proto::hive::need_line`): only its words count here, and the
//! list draws the answers as buttons (`answer.rs`, `needs_list.rs`).
//!
//! A line the person put off or let go (H19) isn't counted anywhere until
//! its time is up.

use super::*;

/// One thing that needs the person.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Need {
    /// A line of the bug's digest: its words, the answers it offers, and
    /// the crew session it names.
    Digest {
        text: SharedString,
        choices: Vec<SharedString>,
        crew: Option<String>,
    },
    /// A crew session that waits on an answer or failed, which no line
    /// names.
    Crew(ChildChatRow),
}

/// Whether `row` waits on the person or failed.
fn crew_needs(row: &ChildChatRow) -> bool {
    matches!(
        row.status,
        ChatIndicator::AwaitingInput | ChatIndicator::Errored
    )
}

/// The crew session `line` names: the longest title it contains, whatever
/// the case. A title shorter than four letters names nothing.
fn named_crew<'a>(line: &str, crew: &'a [ChildChatRow]) -> Option<&'a ChildChatRow> {
    let line = line.to_lowercase();
    crew.iter()
        .filter(|row| {
            let title = row.title.trim().to_lowercase();
            title.chars().count() >= 4 && line.contains(&title)
        })
        .max_by_key(|row| row.title.len())
}

/// The digest's lines first, then the crew sessions that need the person
/// and that no line names.
pub(super) fn merged_needs(digest: &[String], crew: &[ChildChatRow]) -> Vec<Need> {
    let mut named: Vec<&str> = Vec::new();
    let mut needs: Vec<Need> = digest
        .iter()
        .map(|line| {
            let line = halterio_proto::hive::need_line(line);
            let row = named_crew(&line.text, crew);
            if let Some(row) = row {
                named.push(&row.chat_id);
            }
            Need::Digest {
                text: line.text.into(),
                choices: line.choices.into_iter().map(Into::into).collect(),
                crew: row.map(|row| row.chat_id.clone()),
            }
        })
        .collect();
    needs.extend(
        crew.iter()
            .filter(|row| crew_needs(row) && !named.contains(&row.chat_id.as_str()))
            .cloned()
            .map(Need::Crew),
    );
    needs
}

/// The digest lines that don't stand for a crew session already waiting on
/// the person: what the bug's row adds to its crew's count.
pub(super) fn digest_only(digest: &[String], crew: &[ChildChatRow]) -> usize {
    digest
        .iter()
        .filter(|line| {
            named_crew(&halterio_proto::hive::need_line(line).text, crew)
                .is_none_or(|row| row.status != ChatIndicator::AwaitingInput)
        })
        .count()
}

/// How many things `bug_id` itself asks the person for now, over what its
/// crew's own count says: its outcome's (H20, §10), then the digest lines
/// that aren't put off or let go (H19).
pub(super) fn own_needs(
    state: &AppState,
    bug_id: &str,
    crew: &[ChildChatRow],
    now: DateTime<Utc>,
) -> usize {
    digest_only(&open_lines(state, bug_id, now), crew)
        + usize::from(outcome::synced_ask(state, bug_id).is_some())
}

fn open_lines(state: &AppState, bug_id: &str, now: DateTime<Utc>) -> Vec<String> {
    halterio_proto::hive::open_needs(
        &state.sidebar_preferences.hive_needs,
        bug_id,
        now.timestamp_millis(),
    )
}

/// Whether `chat_id` is a bug that asks for the person: with a digest line
/// that isn't put off, or its outcome.
pub(crate) fn digest_needs_you(state: &AppState, chat_id: &str) -> bool {
    halterio_proto::hive::bug(&state.sidebar_preferences.hive, chat_id).is_some()
        && (!open_lines(state, chat_id, Utc::now()).is_empty()
            || outcome::synced_ask(state, chat_id).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, title: &str, status: ChatIndicator) -> ChildChatRow {
        let mut row = ChildChatRow::fixture(id);
        row.title = title.to_owned().into();
        row.status = status;
        row
    }

    #[test]
    fn a_line_that_names_a_crew_session_stands_for_it() {
        let crew = [
            row("w", "Stripe webhook retries", ChatIndicator::AwaitingInput),
            row("t", "Cart totals API", ChatIndicator::Errored),
            row("d", "Cart drawer UI", ChatIndicator::Working),
            row("x", "UI", ChatIndicator::AwaitingInput),
        ];
        let digest = vec![
            "Stripe webhook retries: pick three retries or five".to_owned(),
            "Approve the cart drawer ui pull request #413".to_owned(),
            "Name the new bug".to_owned(),
        ];
        let needs = merged_needs(&digest, &crew);
        assert_eq!(
            needs[..3],
            [
                Need::Digest {
                    text: digest[0].clone().into(),
                    choices: vec![],
                    crew: Some("w".into()),
                },
                Need::Digest {
                    text: digest[1].clone().into(),
                    choices: vec![],
                    crew: Some("d".into()),
                },
                Need::Digest {
                    text: digest[2].clone().into(),
                    choices: vec![],
                    crew: None,
                },
            ]
        );
        // The failed one and the short title no line names; the webhook
        // session isn't said twice.
        let rest: Vec<&str> = needs[3..]
            .iter()
            .map(|need| match need {
                Need::Crew(row) => row.chat_id.as_str(),
                Need::Digest { .. } => "digest",
            })
            .collect();
        assert_eq!(rest, ["t", "x"]);

        // The row: the webhook line is the waiting session; the other two add.
        assert_eq!(digest_only(&digest, &crew), 2);
        assert!(merged_needs(&[], &crew[2..3]).is_empty());
    }

    #[test]
    fn a_line_s_answers_are_its_buttons_and_never_name_a_crew_session() {
        let crew = [
            row("w", "Stripe webhook retries", ChatIndicator::Working),
            row("d", "Cart drawer UI", ChatIndicator::AwaitingInput),
        ];
        let digest = vec![
            "Stripe webhook retries: retry three times or page you? [Retry three times | Page me]"
                .to_owned(),
            "Which goes first? [Cart drawer UI | Checkout totals]".to_owned(),
        ];
        let needs = merged_needs(&digest, &crew);
        assert_eq!(
            needs[0],
            Need::Digest {
                text: "Stripe webhook retries: retry three times or page you?".into(),
                choices: vec!["Retry three times".into(), "Page me".into()],
                crew: Some("w".into()),
            }
        );
        // An answer that is a crew session's title doesn't make the line
        // stand for that session: it is still listed, and the row counts both.
        assert_eq!(
            needs[1],
            Need::Digest {
                text: "Which goes first?".into(),
                choices: vec!["Cart drawer UI".into(), "Checkout totals".into()],
                crew: None,
            }
        );
        assert!(matches!(&needs[2], Need::Crew(row) if row.chat_id == "d"));
        assert_eq!(digest_only(&digest, &crew), 2);
    }

    #[test]
    fn a_bug_s_row_counts_its_digest_and_says_when_it_asks() {
        let line = |attention: Option<&str>, quiet: Option<&str>| BugLine {
            attention: attention.map(|text| text.to_owned().into()),
            quiet: quiet.map(|text| text.to_owned().into()),
        };
        let alone = SideChatRollup::default();
        let crew = SideChatRollup {
            live: 3,
            needs_you: 1,
            running: 2,
        };
        assert_eq!(
            bug_line_with(ChatIndicator::Idle, alone, 2, Some("x")),
            line(Some("2 need you"), None)
        );
        assert_eq!(
            bug_line_with(ChatIndicator::Working, crew, 1, None),
            line(Some("2 need you"), Some("2 running"))
        );
        assert_eq!(
            bug_line_with(ChatIndicator::AwaitingInput, crew, 1, None),
            line(Some("Answer its question"), Some("2 more need you"))
        );
        assert_eq!(
            bug_line_with(ChatIndicator::AwaitingInput, alone, 0, None),
            line(Some("Answer its question"), None)
        );
        assert_eq!(
            bug_status_with(ChatIndicator::Idle, alone, 1),
            ChatIndicator::AwaitingInput
        );
        assert_eq!(
            bug_status_with(ChatIndicator::Idle, alone, 0),
            ChatIndicator::Idle
        );
    }
}
