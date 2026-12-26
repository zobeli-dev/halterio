//! "Done" in a bug's Overview on the phones (H9, docs/design/hive.md §6):
//! its settled crew, the newest first, each with the first line of the
//! report it left in the bug's home and its pull request. The rules are
//! `halterio_proto::hive_done`, as on the desktop (`shell/hive/done.rs`);
//! the reports come with the home listing the Overview already reads.

use halterio_proto::hive::HomeFile;
use halterio_proto::hive_done::{DONE_SHOWN, report_for, report_line, report_pull_request};

use crate::hive::{HiveChat, HiveHomeFile};

/// One settled crew session as the Done block lists it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HiveDoneRow {
    pub id: String,
    pub title: String,
    /// The first line of its report; `None` when no report was kept ("No
    /// report kept").
    pub line: Option<String>,
    /// Its pull request: the session's own, else the one its report names.
    /// Only a whole `http(s)://` link.
    pub pull_request_url: Option<String>,
    /// The chip's text: "#412", or "Pull request" when the URL has no
    /// number.
    pub pull_request_label: Option<String>,
    /// `now`, `5m`, `3h`, `2d`, …
    pub age: String,
    pub activity_ms: i64,
}

/// How many rows Done shows before "Show N more".
#[uniffi::export]
pub fn hive_done_shown() -> u32 {
    DONE_SHOWN as u32
}

/// `#412` for a URL ending in a number, else "Pull request".
fn chip(number: Option<u64>) -> String {
    match number {
        Some(number) => format!("#{number}"),
        None => "Pull request".into(),
    }
}

/// The number a pull request URL ends in.
fn number_of(url: &str) -> Option<u64> {
    url.trim_end_matches('/').rsplit('/').next()?.parse().ok()
}

/// Whether `url` is a whole `http(s)://` link, as the report's is checked.
fn is_link(url: &str) -> bool {
    report_pull_request(&format!("Pull request: {url}\n")).is_some_and(|(found, _)| found == url)
}

/// `bug_id`'s settled crew, the newest first, with what `files` (its home's
/// listing, empty while unread) says of each. A settled crew session is an
/// archived chat whose parent is the bug or one of `thread_ids`, its other
/// conversations (H13, every row naming the bug, settled ones too: nothing
/// else lists their crew), as the desktop's `done_rows`.
#[uniffi::export]
pub fn hive_done(
    bug_id: String,
    thread_ids: Vec<String>,
    chats: Vec<HiveChat>,
    files: Vec<HiveHomeFile>,
    now_ms: i64,
) -> Vec<HiveDoneRow> {
    let files: Vec<HomeFile> = files
        .into_iter()
        .map(|file| HomeFile {
            name: file.name,
            bytes: file.bytes,
            modified_ms: file.modified_ms,
            preview: file.preview,
            tidied: None,
        })
        .collect();
    let mut rows: Vec<HiveDoneRow> = chats
        .iter()
        .filter(|chat| {
            chat.node.archived
                && chat
                    .node
                    .parent_chat_id
                    .as_deref()
                    .is_some_and(|parent| parent == bug_id || thread_ids.iter().any(|id| id == parent))
        })
        .map(|chat| {
            let report = report_for(&files, &chat.node.id).map(|file| file.preview.as_str());
            let own = chat
                .pull_request_url
                .as_deref()
                .map(str::trim)
                .filter(|url| is_link(url))
                .map(|url| (url.to_owned(), number_of(url)));
            let pull_request = own.or_else(|| report.and_then(report_pull_request));
            HiveDoneRow {
                id: chat.node.id.clone(),
                title: crate::hive::crew_title(chat),
                line: report.and_then(report_line),
                pull_request_label: pull_request.as_ref().map(|(_, number)| chip(*number)),
                pull_request_url: pull_request.map(|(url, _)| url),
                age: crate::hive::age(chat.node.activity_ms, now_ms),
                activity_ms: chat.node.activity_ms,
            }
        })
        .collect();
    rows.sort_by(|a, b| b.activity_ms.cmp(&a.activity_ms).then_with(|| a.id.cmp(&b.id)));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hive::{HiveFileKind, HiveHomeFile};
    use crate::side_chats::{ChatNode, ChatStatus};

    const NOW: i64 = 1_800_000_000_000;

    fn chat(id: &str, parent: Option<&str>, archived: bool, minutes_ago: i64) -> HiveChat {
        HiveChat {
            node: ChatNode {
                id: id.into(),
                parent_chat_id: parent.map(str::to_owned),
                archived,
                status: ChatStatus::Idle,
                branch: None,
                activity_ms: NOW - minutes_ago * 60_000,
            },
            title: format!("Title {id}"),
            preview: None,
            pull_request_url: None,
        }
    }

    fn file(name: &str, modified_ms: i64, preview: &str) -> HiveHomeFile {
        HiveHomeFile {
            name: name.into(),
            title: String::new(),
            bytes: preview.len() as u64,
            modified_ms,
            preview: preview.into(),
            kind: HiveFileKind::Report,
            tidied: None,
        }
    }

    #[test]
    fn settled_crew_list_newest_first_with_their_reports() {
        let mut own_pr = chat("crewtax1", Some("bug"), true, 30);
        own_pr.pull_request_url = Some("https://github.com/o/r/pull/77".into());
        let chats = vec![
            chat("bug", None, false, 1),
            chat("crewcoup", Some("bug"), true, 5),
            own_pr,
            // Live crew and another bug's settled crew aren't Done.
            chat("crewlive", Some("bug"), false, 2),
            chat("othercrew", Some("other"), true, 1),
        ];
        let files = vec![
            file(
                "reports/coupon-codes-crewcoup.md",
                10,
                "# Coupon codes\n\nIts result: done\n- Codes are case-insensitive now\nPull request: https://github.com/o/r/pull/412\n",
            ),
            file("reports/tax-crewtax1.md", 9, "Pull request: https://github.com/o/r/pull/9\nRounded to cents\n"),
        ];
        let rows = hive_done("bug".into(), Vec::new(), chats, files, NOW);
        let ids: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(ids, ["crewcoup", "crewtax1"]);
        assert_eq!(rows[0].line.as_deref(), Some("Codes are case-insensitive now"));
        assert_eq!(rows[0].pull_request_label.as_deref(), Some("#412"));
        assert_eq!(
            rows[0].pull_request_url.as_deref(),
            Some("https://github.com/o/r/pull/412")
        );
        assert_eq!(rows[0].age, "5m");
        // The session's own pull request comes before its report's.
        assert_eq!(rows[1].pull_request_label.as_deref(), Some("#77"));
        assert_eq!(rows[1].line.as_deref(), Some("Rounded to cents"));
    }

    #[test]
    fn no_report_no_line_and_a_bad_link_is_no_chip() {
        let mut odd = chat("crewodd1", Some("bug"), true, 3);
        odd.pull_request_url = Some("javascript:alert(1)".into());
        let files = vec![file(
            "reports/x-crewodd1.md",
            1,
            "Did it\nPull request: https://example.com/a b\n",
        )];
        let rows = hive_done("bug".into(), Vec::new(), vec![odd.clone()], files, NOW);
        assert_eq!(rows[0].line.as_deref(), Some("Did it"));
        assert_eq!(rows[0].pull_request_url, None);
        let rows = hive_done("bug".into(), Vec::new(), vec![odd], Vec::new(), NOW);
        assert_eq!(rows[0].line, None);
        // A link without a number is still a pull request.
        let mut plain = chat("crewpl", Some("bug"), true, 3);
        plain.pull_request_url = Some("https://example.com/review".into());
        let rows = hive_done("bug".into(), Vec::new(), vec![plain], Vec::new(), NOW);
        assert_eq!(rows[0].pull_request_label.as_deref(), Some("Pull request"));
        assert_eq!(hive_done_shown(), 5);
    }

    /// H13: the crew a conversation of the bug started is the bug's crew,
    /// a settled conversation's too (desktop `done_rows`).
    #[test]
    fn a_conversations_settled_crew_is_the_bugs() {
        let chats = vec![
            chat("own", Some("bug"), true, 1),
            chat("frommorn", Some("t1"), true, 2),
            chat("fromold", Some("t2"), true, 3),
            chat("t2", None, true, 4),
            chat("notours", Some("t9"), true, 1),
        ];
        let rows = hive_done("bug".into(), vec!["t1".into(), "t2".into()], chats.clone(), Vec::new(), NOW);
        let ids: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(ids, ["own", "frommorn", "fromold"]);
        let rows = hive_done("bug".into(), Vec::new(), chats, Vec::new(), NOW);
        assert_eq!(rows.len(), 1);
    }
}
