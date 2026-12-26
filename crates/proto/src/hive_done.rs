//! A bug's settled crew and the reports they left (H9, docs/design/hive.md
//! §6, "Done"). The engine names a crew session's report after it
//! (`reports/<title>-<key>.md`); the Overview, the web app and the phones
//! find it again by the same key and show its first line. One rule, here.

use crate::hive::HomeFile;

/// The Done block shows this many settled crew sessions before "Show more".
pub const DONE_SHOWN: usize = 5;

/// The most a row's line holds before it is cut with "…".
const LINE_CHARS: usize = 160;

/// The key a crew session's report carries in its name: the first eight
/// ASCII letters and digits of its chat id.
pub fn report_key(chat_id: &str) -> String {
    chat_id
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(8)
        .collect()
}

/// `chat_id`'s report among a home's files: `reports/<anything>-<key>.md` or
/// `reports/<key>.md`; the newest when there are several.
pub fn report_for<'a>(files: &'a [HomeFile], chat_id: &str) -> Option<&'a HomeFile> {
    let key = report_key(chat_id);
    if key.is_empty() {
        return None;
    }
    files
        .iter()
        .filter(|file| {
            let Some(stem) = file
                .name
                .strip_prefix("reports/")
                .and_then(|name| name.strip_suffix(".md"))
            else {
                return false;
            };
            stem == key
                || stem
                    .strip_suffix(key.as_str())
                    .is_some_and(|head| head.ends_with('-'))
        })
        .max_by_key(|file| file.modified_ms)
}

/// What a report says, in one line: its first line that isn't blank, a
/// heading or one of the labels the engine writes ("Its result: done",
/// "Branch: …"), without a list mark, at most 160 characters.
pub fn report_line(text: &str) -> Option<String> {
    const LABELS: [&str; 5] = [
        "Its result:",
        "Its last reply:",
        "Branch:",
        "Files:",
        "Pull request:",
    ];
    let line = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !is_heading(line))
        .find(|line| !LABELS.iter().any(|label| line.starts_with(label)))?;
    let line = strip_list_mark(line);
    if line.is_empty() {
        return None;
    }
    if line.chars().count() <= LINE_CHARS {
        return Some(line.to_owned());
    }
    let cut: String = line.chars().take(LINE_CHARS - 1).collect();
    Some(format!("{}…", cut.trim_end()))
}

/// A Markdown heading: a run of `#` then a space (or nothing). `#412 is
/// merged` is a line, not a heading.
fn is_heading(line: &str) -> bool {
    let rest = line.trim_start_matches('#');
    rest.len() < line.len() && (rest.is_empty() || rest.starts_with(' '))
}

/// The line without its list marks (`- `, `* `, `+ `, nested ones too);
/// `**bold**` keeps its stars.
fn strip_list_mark(mut line: &str) -> &str {
    loop {
        line = line.trim();
        match line.strip_prefix(['-', '*', '+']) {
            Some(rest) if rest.is_empty() || rest.starts_with(' ') => line = rest,
            _ => return line,
        }
    }
}

/// The pull request a report names (`Pull request: <url>`): its URL, and
/// its number when the URL ends in one.
///
/// The report holds agent text nobody checked (its summary, its last
/// reply, a file a lead wrote), and the chip opens the URL: only a whole
/// `http(s)://` link with no spaces or control characters counts, on a line
/// that ends in the text (the listing's preview is cut at 400 characters,
/// and a cut URL would open the wrong pull request). A summary line such
/// as `Pull request: none yet` doesn't hide the engine's own line after it.
pub fn report_pull_request(text: &str) -> Option<(String, Option<u64>)> {
    let url = text
        .split_inclusive('\n')
        .filter(|line| line.ends_with('\n'))
        .filter_map(|line| line.trim().strip_prefix("Pull request:"))
        .map(str::trim)
        .find(|url| is_link(url))?;
    let number = url
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .and_then(|last| last.parse().ok());
    Some((url.to_owned(), number))
}

/// A whole `http(s)://` link: nothing a click could run or open locally.
fn is_link(url: &str) -> bool {
    (url.starts_with("https://") || url.starts_with("http://"))
        && url.len() <= 2048
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, modified_ms: i64) -> HomeFile {
        HomeFile {
            name: name.into(),
            bytes: 1,
            modified_ms,
            preview: String::new(),
            tidied: None,
        }
    }

    #[test]
    fn the_key_is_the_first_eight_letters_and_digits() {
        assert_eq!(report_key("0f3a91c2-aa77-4e1b"), "0f3a91c2");
        assert_eq!(report_key("ab-cd-ef-gh-ij"), "abcdefgh");
        assert_eq!(report_key("77aa"), "77aa");
        assert_eq!(report_key("--"), "");
    }

    #[test]
    fn a_report_is_found_by_its_key_and_the_newest_wins() {
        let files = [
            file("NOTES.md", 9),
            file("reports/x0f3a91c2.md", 9),
            file("reports/fix-it-0f3a91c2.md", 1),
            file("reports/0f3a91c2.md", 2),
            file("reports/other-77aa0000.md", 9),
        ];
        let found = report_for(&files, "0f3a91c2-aa").unwrap();
        assert_eq!(found.name, "reports/0f3a91c2.md", "the newer of two");
        let only = report_for(&files[..3], "0f3a91c2-aa").unwrap();
        assert_eq!(only.name, "reports/fix-it-0f3a91c2.md");
        assert!(report_for(&files[..2], "0f3a91c2-aa").is_none());
        assert!(report_for(&files, "--").is_none());
    }

    #[test]
    fn the_line_skips_headings_and_the_engines_labels() {
        assert_eq!(
            report_line(
                "# Fix it\n\nIts result: done\nGreen now.\nPull request: https://x/pull/1\n"
            )
            .as_deref(),
            Some("Green now.")
        );
        assert_eq!(
            report_line("# T\n\nIts last reply:\nI fixed it.\n").as_deref(),
            Some("I fixed it.")
        );
        assert_eq!(
            report_line("# T\n\n- Totals round half up\n").as_deref(),
            Some("Totals round half up")
        );
        let long = "a".repeat(200);
        let cut = report_line(&long).unwrap();
        assert_eq!(cut.chars().count(), 160);
        assert!(cut.ends_with('…'));
        assert_eq!(report_line("# Only\n\n## Headings\n"), None);
        assert_eq!(
            report_line("# T\n\n**Done.** Totals round half up.\n").as_deref(),
            Some("**Done.** Totals round half up.")
        );
        assert_eq!(
            report_line("#412 is merged, CI is green\n").as_deref(),
            Some("#412 is merged, CI is green")
        );
        assert_eq!(report_line("  - * nested\n").as_deref(), Some("nested"));
        assert_eq!(report_line("Its result: done\nBranch: x\n"), None);
    }

    #[test]
    fn the_pull_request_is_read_from_its_line() {
        let text = "# Coupons\n\nIts result: done\nApplied.\nPull request: https://github.com/acme/fieldnotes/pull/412\n";
        assert_eq!(
            report_pull_request(text),
            Some((
                "https://github.com/acme/fieldnotes/pull/412".into(),
                Some(412)
            ))
        );
        assert_eq!(
            report_pull_request("Pull request: https://example.com/review\n"),
            Some(("https://example.com/review".into(), None))
        );
    }

    #[test]
    fn only_a_whole_http_link_is_a_pull_request() {
        // Agent text, not a link: no chip.
        assert_eq!(
            report_pull_request("Pull request: not opened, tests still fail\n"),
            None
        );
        assert_eq!(report_pull_request("Pull request: none yet\n"), None);
        assert_eq!(report_pull_request("Pull request: file:///x/412\n"), None);
        assert_eq!(
            report_pull_request("Pull request: \\\\host\\share\\tool.exe\n"),
            None
        );
        assert_eq!(
            report_pull_request("Pull request: https://x/pull/1 rm -rf\n"),
            None
        );
        // The preview was cut inside the line: no chip rather than #41.
        assert_eq!(
            report_pull_request("Applied.\nPull request: https://github.com/acme/app/pull/41"),
            None
        );
        // The engine's line after a summary line that isn't a link.
        assert_eq!(
            report_pull_request("Pull request: none\nPull request: https://g/p/pull/7\n"),
            Some(("https://g/p/pull/7".into(), Some(7)))
        );
        assert_eq!(
            report_pull_request("Its result: done\nNo pull request."),
            None
        );
    }
}
