//! What the engine keeps for a lead, so the lead doesn't have to (H12,
//! docs/design/hive.md §5): the guide ends with "Crew now", a table of the
//! bug's crew as it is (session, state, pull request, last report), and
//! "Since your last turn", what changed in the crew between the start of the
//! lead's previous turn and the start of this one.
//!
//! Both are written into `LEAD.md` by [`guide_section`], which runs on every
//! rewrite of the guide: twice per run and on every `HiveFiles` read. So
//! "your last turn" can't be "the last time the guide was written". It is
//! kept in a hidden file in the home, [`TURN_FILE`], written once at the
//! start of a lead's run ([`begin_turn`], from `hive::prepare_run`): the crew
//! then, and the crew at the start of the turn before. "Since" is the
//! difference between the two, plus the reports kept in between, so it is
//! the same however often the guide is rewritten during one turn, needs no
//! event log and survives a restart.
//!
//! The file is the host's bookkeeping: no other device needs it, and the
//! home's listing and reads (`hive::list`, `hive::read`) don't serve it.

use std::collections::HashSet;
use std::path::Path;

use chrono::{DateTime, Utc};
use halterio_proto::session_pull_requests::SessionPullRequest;
use halterio_proto::{ChangeRequestState, Chat, DoneStatus, Session, SessionStatus};
use serde::{Deserialize, Serialize};

use super::{GuideContext, REPORTS_DIR};

/// The turn bookkeeping in a bug's home.
pub const TURN_FILE: &str = ".lead-turn.json";
/// How many crew sessions the table lists; the Overview lists them all.
pub const CREW_TABLE_MAX: usize = 20;
/// How many lines "Since your last turn" has.
const SINCE_MAX: usize = 20;
/// How much of a session's title the table shows.
const TITLE_CHARS: usize = 60;
const TURNS_VERSION: u32 = 1;

/// One crew session, as a turn started with it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrewLine {
    pub id: String,
    pub title: String,
    /// "running", "needs an answer", "failed", "done" or "idle".
    pub state: String,
    /// "#412 open", "#412" before its first read; `None` without one.
    #[serde(default)]
    pub pull_request: Option<String>,
}

/// The crew at the start of one turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Turn {
    pub turn_started_ms: i64,
    #[serde(default)]
    pub crew: Vec<CrewLine>,
}

/// [`TURN_FILE`]: this turn's start and crew, and the turn before's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Turns {
    pub version: u32,
    pub turn_started_ms: i64,
    #[serde(default)]
    pub crew: Vec<CrewLine>,
    #[serde(default)]
    pub previous: Option<Turn>,
    /// The person's message whose run started this turn. A retry or resend
    /// of the same message (a start retry, IM20's turn retry, a resend after
    /// a plan limit) is the same turn and doesn't move the window. Missing
    /// in a file written before it was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
}

/// A report in the home's `reports/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// `reports/<name>.md`, as the lead reads it.
    pub name: String,
    pub modified_ms: i64,
}

/// A row of the "Crew now" table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrewRow {
    pub line: CrewLine,
    /// The newest report its session handed back.
    pub report: Option<Report>,
}

/// The reports in `home`, unsorted. Reads names and times, never contents.
pub fn reports(home: &Path) -> Vec<Report> {
    std::fs::read_dir(home.join(REPORTS_DIR))
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            if !name.ends_with(".md") {
                return None;
            }
            let meta = entry.metadata().ok().filter(|meta| meta.is_file())?;
            let modified_ms = meta
                .modified()
                .ok()
                .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |since| since.as_millis() as i64);
            Some(Report {
                name: format!("{REPORTS_DIR}/{name}"),
                modified_ms,
            })
        })
        .collect()
}

/// Whether `report` is `child_id`'s, by `hive::report_name`'s scheme:
/// `<slug>-<id8>.md`, or `<id8>.md` for a session without a title.
fn is_report_of(report: &Report, short: &str) -> bool {
    if short.is_empty() {
        return false;
    }
    report
        .name
        .strip_prefix(&format!("{REPORTS_DIR}/"))
        .and_then(|file| file.strip_suffix(".md"))
        .is_some_and(|stem| stem == short || stem.ends_with(&format!("-{short}")))
}

/// A title as one table cell: trimmed, on one line, without the table's
/// `|`, cut to [`TITLE_CHARS`].
fn cell_title(title: Option<&str>) -> String {
    let title: String = title
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('|', "/");
    if title.is_empty() {
        return "Untitled".into();
    }
    if title.chars().count() <= TITLE_CHARS {
        return title;
    }
    let cut: String = title.chars().take(TITLE_CHARS - 1).collect();
    format!("{}…", cut.trim_end())
}

/// The newest visible pull request of `session_id`, as the table says it.
fn pull_request(session_id: &str, pull_requests: &[SessionPullRequest]) -> Option<String> {
    let pr = pull_requests
        .iter()
        .filter(|pr| pr.session_id == session_id && pr.is_visible())
        .max_by_key(|pr| pr.linked_at_ms)?;
    let number = pr
        .summary
        .as_ref()
        .map(|summary| summary.number)
        .or_else(|| pr.number());
    let Some(number) = number else {
        return Some(pr.url.replace('|', "%7C"));
    };
    Some(match pr.summary.as_ref().map(|summary| summary.state) {
        Some(ChangeRequestState::Open) => format!("#{number} open"),
        Some(ChangeRequestState::Merged) => format!("#{number} merged"),
        Some(ChangeRequestState::Closed) => format!("#{number} closed"),
        None => format!("#{number}"),
    })
}

/// `bug_id`'s crew now, the oldest first: its side chats that aren't
/// settled (archived) or in Recently deleted.
#[cfg(test)]
pub fn crew_rows(
    bug_id: &str,
    chats: &[Chat],
    sessions: &[Session],
    pull_requests: &[SessionPullRequest],
    trashed: &HashSet<String>,
    reports: &[Report],
    now: DateTime<Utc>,
) -> Vec<CrewRow> {
    crew_rows_of(
        &[(bug_id.to_owned(), None)],
        chats,
        sessions,
        pull_requests,
        trashed,
        reports,
        now,
    )
}

/// [`crew_rows`] for the crew of several leads: a bug and its other
/// conversations (H13), each with its conversation's title, `None` for the
/// bug's own. A crew session of a conversation says so after its title.
pub fn crew_rows_of(
    leads: &[(String, Option<String>)],
    chats: &[Chat],
    sessions: &[Session],
    pull_requests: &[SessionPullRequest],
    trashed: &HashSet<String>,
    reports: &[Report],
    now: DateTime<Utc>,
) -> Vec<CrewRow> {
    let lead_of = |chat: &Chat| {
        let parent = chat.parent_chat_id.as_deref()?;
        leads.iter().find(|(id, _)| id == parent)
    };
    let mut crew: Vec<&Chat> = chats
        .iter()
        .filter(|chat| {
            lead_of(chat).is_some() && !chat.archived && !trashed.contains(&chat.id)
        })
        .collect();
    crew.sort_by(|a, b| {
        a.created_at
            .cmp(&b.created_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    crew.into_iter()
        .map(|chat| {
            let session = sessions
                .iter()
                .filter(|session| session.chat_id == chat.id)
                .max_by_key(|session| session.updated_at);
            let short = halterio_proto::hive_done::report_key(&chat.id);
            let report = reports
                .iter()
                .filter(|report| is_report_of(report, &short))
                .max_by(|a, b| {
                    a.modified_ms
                        .cmp(&b.modified_ms)
                        .then_with(|| b.name.cmp(&a.name))
                })
                .cloned();
            let state = crew_state(session, report.is_some(), now);
            let mut title = cell_title(chat.title.as_deref());
            if let Some((_, Some(conversation))) = lead_of(chat) {
                title.push(' ');
                title.push_str(&halterio_proto::hive::in_conversation(&cell_title(Some(
                    conversation,
                ))));
            }
            CrewRow {
                line: CrewLine {
                    id: chat.id.clone(),
                    title,
                    state: state.into(),
                    pull_request: pull_request(&chat.id, pull_requests),
                },
                report,
            }
        })
        .collect()
}

/// A crew session's state from its session row alone. Not from what the
/// person has seen (`display_status` turns a failed or finished session
/// idle once someone opens it): the lead's table mustn't change because the
/// person looked.
fn crew_state(session: Option<&Session>, reported: bool, now: DateTime<Utc>) -> &'static str {
    let Some(session) = session else {
        return if reported { "done" } else { "idle" };
    };
    if !halterio_proto::view::session_stale(session, now) {
        match session.activity_status() {
            SessionStatus::Working => return "running",
            SessionStatus::AwaitingInput => return "needs an answer",
            _ => {}
        }
    }
    // A provider error about to be retried (IM20) is still running.
    if session.retry_pending() {
        return "running";
    }
    let outcome = session.last_turn_outcome.map(|outcome| outcome.status);
    if session.status == SessionStatus::Errored || outcome == Some(DoneStatus::Errored) {
        return "failed";
    }
    if outcome == Some(DoneStatus::Completed) || reported {
        return "done";
    }
    "idle"
}

fn ago(then_ms: i64, now: DateTime<Utc>) -> String {
    let then = DateTime::<Utc>::from_timestamp_millis(then_ms).unwrap_or(now);
    match halterio_proto::view::format_time_ago(then, now).as_str() {
        "now" => "just now".into(),
        ago => format!("{ago} ago"),
    }
}

/// The guide's "## Crew now" section.
pub fn crew_now(rows: &[CrewRow], now: DateTime<Utc>) -> String {
    let mut text = String::from(
        "## Crew now\n\n\
Halterio keeps this from your crew's sessions and rewrites it before every turn, so you don't \
keep crew lines in your notes. A session that is settled or deleted isn't listed.\n\n",
    );
    if rows.is_empty() {
        text.push_str("No crew sessions yet.\n");
        return text;
    }
    text.push_str("| Session | Chat | State | Pull request | Last report |\n");
    text.push_str("| --- | --- | --- | --- | --- |\n");
    // Oldest first, but the newest are the ones still at work: with more
    // than fit, the oldest are left out.
    let hidden = rows.len().saturating_sub(CREW_TABLE_MAX);
    for row in &rows[hidden..] {
        let short: String = row.line.id.chars().take(8).collect();
        let report = row.report.as_ref().map_or_else(
            || "—".to_owned(),
            |report| format!("{}, {}", report.name, ago(report.modified_ms, now)),
        );
        text.push_str(&format!(
            "| {} | `{short}` | {} | {} | {report} |\n",
            row.line.title,
            row.line.state,
            row.line.pull_request.as_deref().unwrap_or("—"),
        ));
    }
    if hidden > 0 {
        text.push_str(&format!(
            "\n…and {hidden} older ones: `list_chats` lists them all.\n"
        ));
    }
    text
}

/// The guide's "## Since your last turn" section: what changed in the crew
/// between the turn before and this one, and the reports kept in between.
/// `None` when there is no turn before to compare with.
pub fn since(turns: &Turns, reports: &[Report]) -> Option<String> {
    let previous = turns.previous.as_ref()?;
    let before = |id: &str| previous.crew.iter().find(|line| line.id == id);
    let now = |id: &str| turns.crew.iter().find(|line| line.id == id);
    let mut lines: Vec<String> = Vec::new();
    for line in &turns.crew {
        if before(&line.id).is_none() {
            lines.push(format!(
                "- New in your crew: {} (chat {}).",
                line.title, line.id
            ));
        }
    }
    for line in &previous.crew {
        if now(&line.id).is_none() {
            lines.push(format!(
                "- {} left the crew (settled, released or deleted).",
                line.title
            ));
        }
    }
    for line in &turns.crew {
        if let Some(old) = before(&line.id)
            && old.state != line.state
        {
            lines.push(format!("- {}: {} → {}.", line.title, old.state, line.state));
        }
    }
    for line in &turns.crew {
        if let Some(old) = before(&line.id)
            && old.pull_request != line.pull_request
        {
            lines.push(match &line.pull_request {
                Some(pr) => format!("- {}: pull request {pr}.", line.title),
                None => format!("- {}: no pull request linked now.", line.title),
            });
        }
    }
    let mut kept: Vec<&Report> = reports
        .iter()
        .filter(|report| {
            report.modified_ms >= previous.turn_started_ms
                && report.modified_ms < turns.turn_started_ms
        })
        .collect();
    kept.sort_by(|a, b| {
        a.modified_ms
            .cmp(&b.modified_ms)
            .then_with(|| a.name.cmp(&b.name))
    });
    for report in kept {
        lines.push(format!("- Report kept: {}.", report.name));
    }

    let mut text = String::from("## Since your last turn\n\n");
    if lines.is_empty() {
        text.push_str("Nothing changed in your crew.\n");
        return Some(text);
    }
    let more = lines.len().saturating_sub(SINCE_MAX);
    for line in lines.into_iter().take(SINCE_MAX) {
        text.push_str(&line);
        text.push('\n');
    }
    if more > 0 {
        text.push_str(&format!("- …and {more} more.\n"));
    }
    Some(text)
}

/// [`TURN_FILE`] in `home`. `None` when there is none, or it doesn't parse
/// or is of a version this engine doesn't know: then this turn has no
/// "Since" section, and the next run start writes a good one.
pub fn read_turns(home: &Path) -> Option<Turns> {
    let text = std::fs::read_to_string(home.join(TURN_FILE)).ok()?;
    serde_json::from_str::<Turns>(&text)
        .ok()
        .filter(|turns| turns.version == TURNS_VERSION)
}

/// A lead's turn starts at `now_ms` with `crew`: what was this turn becomes
/// the turn before. Written whole, then renamed, so a reader never sees half.
/// A run of the same `message_id` as the turn's is a retry of that turn and
/// leaves the file as it is: its "since" stays the person's last real turn.
pub fn begin_turn(
    home: &Path,
    crew: Vec<CrewLine>,
    now_ms: i64,
    message_id: Option<&str>,
) -> std::io::Result<()> {
    let stored = read_turns(home);
    if message_id.is_some()
        && stored
            .as_ref()
            .is_some_and(|turns| turns.message_id.as_deref() == message_id)
    {
        return Ok(());
    }
    let previous = stored.map(|turns| Turn {
        turn_started_ms: turns.turn_started_ms,
        crew: turns.crew,
    });
    let turns = Turns {
        version: TURNS_VERSION,
        turn_started_ms: now_ms,
        crew,
        previous,
        message_id: message_id.map(str::to_owned),
    };
    std::fs::create_dir_all(home)?;
    let tmp = home.join(format!("{TURN_FILE}.tmp"));
    std::fs::write(&tmp, serde_json::to_vec_pretty(&turns)?)?;
    std::fs::rename(tmp, home.join(TURN_FILE))
}

/// `bug_id`'s crew now, read from the host's registry and `home`'s reports.
pub fn rows_now(
    workspace: &crate::workspace_host::WorkspaceHost,
    bug_id: &str,
    reports: &[Report],
    now: DateTime<Utc>,
) -> Vec<CrewRow> {
    let chats = workspace.read_chats().unwrap_or_default();
    let sessions = workspace.read_sessions().unwrap_or_default();
    // Only the links, not the whole preferences snapshot: this runs on every
    // rewrite of the guide.
    let pull_requests = workspace.session_pull_requests();
    let trashed: HashSet<String> = workspace
        .trashed_sessions()
        .into_iter()
        .map(|trashed| trashed.session_id)
        .collect();
    // H13: the crew of the bug's other conversations is its crew too.
    crew_rows_of(
        &crate::hive_threads::leads(workspace, bug_id),
        &chats,
        &sessions,
        &pull_requests,
        &trashed,
        reports,
        now,
    )
}

/// [`super::GuideSection`]: "Crew now", then "Since your last turn" when
/// there was a turn before.
pub(super) fn guide_section(cx: &GuideContext<'_>) -> Option<String> {
    let now = Utc::now();
    let reports = reports(cx.home);
    let rows = rows_now(cx.workspace, cx.chat_id, &reports, now);
    let mut text = crew_now(&rows, now);
    if let Some(since) = read_turns(cx.home).and_then(|turns| since(&turns, &reports)) {
        text.push('\n');
        text.push_str(&since);
    }
    Some(text)
}

/// Start a lead's turn in `home`: its crew now becomes the turn's snapshot.
pub(super) fn start(
    workspace: &crate::workspace_host::WorkspaceHost,
    bug_id: &str,
    home: &Path,
    message_id: Option<&str>,
) {
    let now = Utc::now();
    let crew = rows_now(workspace, bug_id, &reports(home), now)
        .into_iter()
        .map(|row| row.line)
        .collect();
    if let Err(error) = begin_turn(home, crew, now.timestamp_millis(), message_id) {
        tracing::warn!(%error, chat = %bug_id, "couldn't keep the lead's turn");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(id: &str, parent: Option<&str>, title: &str, minute: u32) -> Chat {
        serde_json::from_value(serde_json::json!({
            "id": id, "deviceId": "d", "title": title, "archived": false,
            "parentChatId": parent,
            "createdAt": format!("2026-11-20T10:{minute:02}:00Z"),
        }))
        .unwrap()
    }

    fn session(chat_id: &str, status: &str, now: DateTime<Utc>) -> Session {
        serde_json::from_value(serde_json::json!({
            "chatId": chat_id, "deviceId": "d", "status": status,
            "updatedAt": now.to_rfc3339(),
        }))
        .unwrap()
    }

    fn line(id: &str, state: &str, pr: Option<&str>) -> CrewLine {
        CrewLine {
            id: id.into(),
            title: id.into(),
            state: state.into(),
            pull_request: pr.map(str::to_owned),
        }
    }

    #[test]
    fn the_crew_table_has_a_row_a_session() {
        let now = Utc::now();
        let bug = "bug";
        let mut archived = chat("arch0000-1", Some(bug), "Settled", 5);
        archived.archived = true;
        let chats = vec![
            chat("77aa1b2c-3d", Some(bug), "Coupon codes", 3),
            chat("11112222-a", Some(bug), "Cart | totals API", 1),
            chat("33334444-b", Some(bug), "Cart drawer UI", 2),
            archived,
            chat("trash000-1", Some(bug), "Deleted", 6),
            chat("other000-1", Some("someone-else"), "Not crew", 0),
            chat("plain000-1", None, "Plain", 0),
        ];
        let sessions = vec![
            session("11112222-a", "working", now),
            session("33334444-b", "awaitingInput", now),
            session("77aa1b2c-3d", "idle", now),
        ];
        let pull_requests: Vec<SessionPullRequest> = vec![
            serde_json::from_value(serde_json::json!({
                "sessionId": "77aa1b2c-3d", "url": "https://github.com/acme/site/pull/401",
                "source": "created", "linkedAtMs": 1,
            }))
            .unwrap(),
            serde_json::from_value(serde_json::json!({
                "sessionId": "77aa1b2c-3d", "url": "https://github.com/acme/site/pull/413",
                "source": "created", "linkedAtMs": 2,
                "summary": {"provider": "github", "number": 413, "title": "Coupons",
                    "url": "https://github.com/acme/site/pull/413", "state": "merged",
                    "baseRef": "main", "headRef": "coupons"},
            }))
            .unwrap(),
            serde_json::from_value(serde_json::json!({
                "sessionId": "33334444-b", "url": "https://github.com/acme/site/pull/415",
                "source": "created", "linkedAtMs": 3,
            }))
            .unwrap(),
        ];
        let trashed: HashSet<String> = ["trash000-1".to_owned()].into();
        let reports = vec![
            Report {
                name: "reports/coupon-codes-77aa1b2c.md".into(),
                modified_ms: now.timestamp_millis() - 5 * 60_000,
            },
            Report {
                name: "reports/someone-else-99999999.md".into(),
                modified_ms: now.timestamp_millis(),
            },
        ];
        let rows = crew_rows(
            bug,
            &chats,
            &sessions,
            &pull_requests,
            &trashed,
            &reports,
            now,
        );
        let lines: Vec<(&str, &str, &str, Option<&str>)> = rows
            .iter()
            .map(|row| {
                (
                    row.line.id.as_str(),
                    row.line.title.as_str(),
                    row.line.state.as_str(),
                    row.line.pull_request.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            lines,
            [
                ("11112222-a", "Cart / totals API", "running", None),
                (
                    "33334444-b",
                    "Cart drawer UI",
                    "needs an answer",
                    Some("#415")
                ),
                ("77aa1b2c-3d", "Coupon codes", "done", Some("#413 merged")),
            ]
        );
        assert_eq!(
            rows[2].report.as_ref().map(|r| r.name.as_str()),
            Some("reports/coupon-codes-77aa1b2c.md")
        );
        assert!(rows[0].report.is_none());

        let table = crew_now(&rows, now);
        assert!(table.starts_with("## Crew now\n"), "{table}");
        assert!(table.contains("| Session | Chat | State | Pull request | Last report |\n| --- |"));
        assert!(
            table.contains("| Coupon codes | `77aa1b2c` | done | #413 merged | reports/coupon-codes-77aa1b2c.md, 5m ago |"),
            "{table}"
        );
        assert!(
            table.contains("| Cart / totals API | `11112222` | running | — | — |"),
            "{table}"
        );
        assert!(
            !table.contains("Settled") && !table.contains("Deleted") && !table.contains("Not crew")
        );

        // An idle session without a report is idle, not done.
        let rows = crew_rows(bug, &chats, &sessions, &[], &trashed, &[], now);
        assert_eq!(rows[2].line.state, "idle");
        assert_eq!(
            crew_now(&[], now).lines().last(),
            Some("No crew sessions yet.")
        );
    }

    #[test]
    fn more_than_twenty_ends_with_more() {
        let now = Utc::now();
        let chats: Vec<Chat> = (0..23)
            .map(|n| {
                chat(
                    &format!("crew{n:04}-x"),
                    Some("bug"),
                    &format!("Piece {n}"),
                    n,
                )
            })
            .collect();
        let rows = crew_rows("bug", &chats, &[], &[], &HashSet::new(), &[], now);
        assert_eq!(rows.len(), 23);
        let table = crew_now(&rows, now);
        assert_eq!(table.matches("| idle |").count(), CREW_TABLE_MAX);
        // The newest are listed, the three oldest left out.
        assert!(table.contains("| Piece 3 |") && table.contains("| Piece 22 |"));
        assert!(!table.contains("| Piece 2 |") && !table.contains("| Piece 0 |"));
        assert!(
            table.ends_with("…and 3 older ones: `list_chats` lists them all.\n"),
            "{table}"
        );

        let long = "A title that goes on and on, well past what a table cell should hold";
        let cell = cell_title(Some(long));
        assert_eq!(cell.chars().count(), TITLE_CHARS);
        assert!(cell.ends_with('…'));
        assert_eq!(cell_title(Some("  ")), "Untitled");
        assert_eq!(cell_title(Some("Two\nlines")), "Two lines");
    }

    #[test]
    fn since_lists_new_gone_changed_and_reports() {
        let turns = Turns {
            version: 1,
            turn_started_ms: 2_000,
            crew: vec![
                line("a", "done", Some("#412 merged")),
                line("c", "running", None),
            ],
            previous: Some(Turn {
                turn_started_ms: 1_000,
                crew: vec![
                    line("a", "running", Some("#412 open")),
                    line("b", "running", None),
                ],
            }),
            message_id: None,
        };
        let reports = vec![
            Report {
                name: "reports/a-aaaaaaaa.md".into(),
                modified_ms: 1_500,
            },
            Report {
                name: "reports/old-bbbbbbbb.md".into(),
                modified_ms: 900,
            },
            Report {
                name: "reports/next-cccccccc.md".into(),
                modified_ms: 2_000,
            },
        ];
        let text = since(&turns, &reports).unwrap();
        assert_eq!(
            text,
            "## Since your last turn\n\n\
- New in your crew: c (chat c).\n\
- b left the crew (settled, released or deleted).\n\
- a: running → done.\n\
- a: pull request #412 merged.\n\
- Report kept: reports/a-aaaaaaaa.md.\n"
        );

        let first = Turns {
            previous: None,
            ..turns.clone()
        };
        assert_eq!(since(&first, &reports), None);

        let same = Turns {
            previous: Some(Turn {
                turn_started_ms: 1_000,
                crew: turns.crew.clone(),
            }),
            ..turns.clone()
        };
        assert_eq!(
            since(&same, &[]).unwrap(),
            "## Since your last turn\n\nNothing changed in your crew.\n"
        );

        let many = Turns {
            version: 1,
            turn_started_ms: 2_000,
            crew: (0..25)
                .map(|n| line(&format!("s{n}"), "running", None))
                .collect(),
            previous: Some(Turn {
                turn_started_ms: 1_000,
                crew: vec![],
            }),
            message_id: None,
        };
        let text = since(&many, &[]).unwrap();
        assert_eq!(text.matches("New in your crew").count(), SINCE_MAX);
        assert!(text.ends_with("- …and 5 more.\n"), "{text}");
    }

    #[test]
    fn the_state_doesnt_change_when_the_person_looks() {
        let now = Utc::now();
        let seen = |status: &str, outcome: Option<&str>| -> Session {
            let mut row = serde_json::json!({
                "chatId": "c", "deviceId": "d", "status": status,
                "updatedAt": now.to_rfc3339(),
            });
            if let Some(outcome) = outcome {
                row["lastTurnOutcome"] =
                    serde_json::json!({"status": outcome, "finishedAt": now.to_rfc3339()});
            }
            serde_json::from_value(row).unwrap()
        };
        // The chat was opened after its last message: display_status would
        // say Idle for each of these.
        let mut chat = chat("c", Some("bug"), "Piece", 1);
        chat.last_message_at = Some(now - chrono::Duration::minutes(2));
        chat.last_seen_at = Some(now);
        let state = |session: Session, reported: bool| {
            let rows = crew_rows(
                "bug",
                std::slice::from_ref(&chat),
                &[session],
                &[],
                &HashSet::new(),
                &if reported {
                    vec![Report {
                        name: "reports/piece-c.md".into(),
                        modified_ms: now.timestamp_millis(),
                    }]
                } else {
                    vec![]
                },
                now,
            );
            rows[0].line.state.clone()
        };
        assert_eq!(state(seen("errored", None), false), "failed");
        assert_eq!(state(seen("errored", None), true), "failed");
        assert_eq!(state(seen("idle", Some("errored")), true), "failed");
        assert_eq!(state(seen("idle", Some("completed")), false), "done");
        assert_eq!(state(seen("idle", Some("interrupted")), false), "idle");
        assert_eq!(state(seen("idle", None), true), "done");
        assert_eq!(state(seen("working", Some("errored")), false), "running");
        // A session that stopped reporting while "working" isn't running.
        let mut stale = seen("working", Some("completed"));
        stale.updated_at = now - chrono::Duration::hours(2);
        assert_eq!(state(stale, false), "done");
    }

    #[test]
    fn a_retry_of_the_same_message_keeps_the_window() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("hive").join("bug");
        begin_turn(&home, vec![line("a", "running", None)], 1_000, Some("m1")).unwrap();
        begin_turn(&home, vec![line("a", "done", None)], 2_000, Some("m2")).unwrap();
        let turn = read_turns(&home).unwrap();
        // The run for m2 failed and is retried: same message, same turn.
        begin_turn(&home, vec![line("a", "idle", None)], 3_000, Some("m2")).unwrap();
        assert_eq!(read_turns(&home).unwrap(), turn);
        assert_eq!(turn.message_id.as_deref(), Some("m2"));
        assert_eq!(turn.previous.as_ref().map(|p| p.turn_started_ms), Some(1_000));
        // The next message is a new turn.
        begin_turn(&home, vec![], 4_000, Some("m3")).unwrap();
        let next = read_turns(&home).unwrap();
        assert_eq!(next.turn_started_ms, 4_000);
        assert_eq!(next.previous.map(|p| p.turn_started_ms), Some(2_000));
        // A file from before the id was kept reads, and shifts on any message.
        std::fs::write(
            home.join(TURN_FILE),
            r#"{"version":1,"turnStartedMs":5000,"crew":[]}"#,
        )
        .unwrap();
        begin_turn(&home, vec![], 6_000, Some("m3")).unwrap();
        assert_eq!(read_turns(&home).unwrap().turn_started_ms, 6_000);
    }

    #[test]
    fn begin_turn_shifts_the_window_and_a_bad_file_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("hive").join("bug");
        assert_eq!(read_turns(&home), None);

        begin_turn(&home, vec![line("a", "running", None)], 1_000, None).unwrap();
        let first = read_turns(&home).unwrap();
        assert_eq!(first.turn_started_ms, 1_000);
        assert_eq!(first.previous, None);

        begin_turn(&home, vec![line("a", "done", None)], 2_000, None).unwrap();
        let second = read_turns(&home).unwrap();
        assert_eq!(second.turn_started_ms, 2_000);
        assert_eq!(second.crew, [line("a", "done", None)]);
        assert_eq!(
            second.previous,
            Some(Turn {
                turn_started_ms: 1_000,
                crew: vec![line("a", "running", None)]
            })
        );
        assert!(!home.join(format!("{TURN_FILE}.tmp")).exists());

        // A file that doesn't parse, or of another version, is no file.
        std::fs::write(home.join(TURN_FILE), "{ not json").unwrap();
        assert_eq!(read_turns(&home), None);
        begin_turn(&home, vec![], 3_000, None).unwrap();
        let fresh = read_turns(&home).unwrap();
        assert_eq!((fresh.turn_started_ms, fresh.previous), (3_000, None));
        std::fs::write(
            home.join(TURN_FILE),
            r#"{"version":2,"turnStartedMs":1,"crew":[]}"#,
        )
        .unwrap();
        assert_eq!(read_turns(&home), None);
    }
}
