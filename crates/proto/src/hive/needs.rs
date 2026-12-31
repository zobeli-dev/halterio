//! What a person can do with a "Needs you" line besides answering it (H19,
//! docs/design/hive.md §5): put it off, let it go, or open the pull request
//! it names.
//!
//! Putting a line off is about the line's words, not its place: the lead
//! rewrites its digest whole, so a line has no id. It comes back when the
//! time is up, or when the lead says it in other words.

use serde::{Deserialize, Serialize};

use super::{HiveNeeds, need_line};

/// A "Needs you" line the person put off or let go, beside the bug's lines.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NeedSnooze {
    /// The line's words as [`need_key`] gives them.
    pub item: String,
    /// When it comes back, Unix ms. `None`: let go, until its words change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_ms: Option<i64>,
}

/// What tells one line from another: its words without its answers, one
/// spelling. Changing only the answers offered doesn't bring a line back.
pub fn need_key(item: &str) -> String {
    need_line(item)
        .text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

impl HiveNeeds {
    /// Whether `item` is put off or let go at `now_ms`.
    pub fn is_hidden(&self, item: &str, now_ms: i64) -> bool {
        let key = need_key(item);
        self.snoozed
            .iter()
            .any(|snooze| snooze.item == key && snooze.until_ms.is_none_or(|until| until > now_ms))
    }

    /// The lines that still ask for the person at `now_ms`.
    pub fn open_items(&self, now_ms: i64) -> impl Iterator<Item = &str> {
        self.items
            .iter()
            .map(String::as_str)
            .filter(move |item| !self.is_hidden(item, now_ms))
    }

    /// When the next line that was put off comes back.
    pub fn next_return(&self, now_ms: i64) -> Option<i64> {
        self.snoozed
            .iter()
            .filter_map(|snooze| snooze.until_ms)
            .filter(|until| *until > now_ms)
            .min()
    }
}

/// `session_id`'s lines that ask for the person at `now_ms`: what a view
/// counts, lists and rings for.
pub fn open_needs(all: &[HiveNeeds], session_id: &str, now_ms: i64) -> Vec<String> {
    all.iter()
        .find(|needs| needs.session_id == session_id)
        .map(|needs| needs.open_items(now_ms).map(str::to_owned).collect())
        .unwrap_or_default()
}

/// `snoozed` as a row keeps it: only lines the bug still lists, one each,
/// none whose time is up.
pub fn clean_snoozed(snoozed: &[NeedSnooze], items: &[String], now_ms: i64) -> Vec<NeedSnooze> {
    let listed: Vec<String> = items.iter().map(|item| need_key(item)).collect();
    let mut clean: Vec<NeedSnooze> = Vec::new();
    for snooze in snoozed {
        if listed.contains(&snooze.item)
            && snooze.until_ms.is_none_or(|until| until > now_ms)
            && !clean.iter().any(|kept| kept.item == snooze.item)
        {
            clean.push(snooze.clone());
        }
    }
    clean
}

/// The pull request a line names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NeedPull {
    /// Its whole address on GitHub.
    Url(String),
    /// "#418": which repository is for the view to know.
    Number(u64),
}

/// The pull request `text` names: its first GitHub address, else its first
/// `#418`. A number inside a word, or an address that isn't a pull
/// request's, is neither.
pub fn need_pull(text: &str) -> Option<NeedPull> {
    let words = || {
        text.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '<' | '>'))
            .map(|word| word.trim_matches(|c: char| matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | '"' | '\'' | '“' | '”' | '’')))
    };
    let number = |digits: &str| {
        (!digits.is_empty() && digits.len() <= 9 && digits.bytes().all(|b| b.is_ascii_digit()))
            .then(|| digits.parse::<u64>().ok())
            .flatten()
            .filter(|n| *n > 0)
    };
    let url = words().find_map(|word| {
        let path = word.strip_prefix("https://github.com/")?;
        let mut parts = path.split('/');
        let (owner, repo, kind) = (parts.next()?, parts.next()?, parts.next()?);
        let digits = parts.next()?.split(['#', '?']).next()?;
        let name = |part: &str| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        };
        (kind == "pull" && name(owner) && name(repo)).then_some(())?;
        let n = number(digits)?;
        Some(format!("https://github.com/{owner}/{repo}/pull/{n}"))
    });
    if let Some(url) = url {
        return Some(NeedPull::Url(url));
    }
    words()
        .find_map(|word| number(word.strip_prefix('#')?))
        .map(NeedPull::Number)
}

/// The address of the pull request `text` names. A bare number is looked up
/// among `linked`, the pull requests of the bug's sessions and its crew's:
/// none, or two repositories with that number, is no address, so a view
/// never opens the wrong one.
pub fn need_pull_url<'a>(
    text: &str,
    linked: impl IntoIterator<Item = &'a str>,
) -> Option<String> {
    let n = match need_pull(text)? {
        NeedPull::Url(url) => return Some(url),
        NeedPull::Number(n) => n,
    };
    let end = format!("/pull/{n}");
    let mut found: Option<&str> = None;
    for url in linked {
        let url = url.trim_end_matches('/');
        if !url.ends_with(&end) {
            continue;
        }
        if found.is_some_and(|seen| !seen.eq_ignore_ascii_case(url)) {
            return None;
        }
        found = Some(url);
    }
    found.map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn needs(items: &[&str], snoozed: &[(&str, Option<i64>)]) -> HiveNeeds {
        HiveNeeds {
            session_id: "c1".into(),
            items: items.iter().map(|item| (*item).to_owned()).collect(),
            updated_at: chrono::DateTime::UNIX_EPOCH,
            from: Vec::new(),
            snoozed: snoozed
                .iter()
                .map(|(item, until_ms)| NeedSnooze {
                    item: need_key(item),
                    until_ms: *until_ms,
                })
                .collect(),
        }
    }

    #[test]
    fn a_line_put_off_comes_back_and_one_let_go_stays_away() {
        let all = [needs(
            &["Merge #412", "Pick a name [A | B]", "Sign the form"],
            &[("Pick a name [B | C]", Some(100)), ("sign  the FORM", None)],
        )];
        assert_eq!(open_needs(&all, "c1", 50), ["Merge #412"]);
        assert_eq!(all[0].next_return(50), Some(100));
        assert_eq!(
            open_needs(&all, "c1", 100),
            ["Merge #412", "Pick a name [A | B]"]
        );
        assert_eq!(all[0].next_return(100), None);
        assert!(open_needs(&all, "other", 0).is_empty());
        // Said in other words, it asks again.
        let reworded = [needs(&["Sign the new form"], &[("Sign the form", None)])];
        assert_eq!(open_needs(&reworded, "c1", 0), ["Sign the new form"]);
    }

    #[test]
    fn a_row_drops_snoozes_of_lines_that_are_gone() {
        let n = needs(
            &["A line", "B line"],
            &[("A line", Some(10)), ("B line", None), ("B line", Some(99)), ("Gone", None)],
        );
        assert_eq!(
            clean_snoozed(&n.snoozed, &n.items, 10),
            [NeedSnooze { item: "b line".into(), until_ms: None }]
        );
    }

    #[test]
    fn a_line_names_one_pull_request() {
        assert_eq!(need_pull("Review #418, cart rounding"), Some(NeedPull::Number(418)));
        assert_eq!(need_pull("Merge (#7)?"), Some(NeedPull::Number(7)));
        assert_eq!(
            need_pull("See #9 at https://github.com/acme/shop/pull/418/files."),
            Some(NeedPull::Url("https://github.com/acme/shop/pull/418".into()))
        );
        for none in [
            "Pick C# or F#",
            "colour #fff",
            "item#4",
            "#0",
            "https://github.com/acme/shop/issues/4",
            "https://evil.example/github.com/a/b/pull/4",
        ] {
            assert_eq!(need_pull(none), None, "{none}");
        }
    }

    #[test]
    fn a_number_opens_only_a_pull_request_the_bug_knows() {
        let linked = [
            "https://github.com/acme/shop/pull/418",
            "https://github.com/acme/shop/pull/18",
            "https://github.com/acme/api/pull/7",
            "https://github.com/acme/shop/pull/7",
        ];
        let url = |text: &str| need_pull_url(text, linked);
        assert_eq!(url("Review #418").as_deref(), Some(linked[0]));
        assert_eq!(url("Review #18").as_deref(), Some(linked[1]));
        assert_eq!(url("Review #7"), None, "two repositories have a #7");
        assert_eq!(url("Review #99"), None);
    }
}
