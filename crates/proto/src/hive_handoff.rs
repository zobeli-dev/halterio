//! Hand something to a bug from any session (H16, docs/design/hive.md §4).
//!
//! `@Scout` in a composer is a chip, `[@Scout](halterio-hive:<bug chat id>)`.
//! A message holding one goes to that bug instead of the session it was typed
//! in: the bug gets it with one header line that says where it came from, so
//! its agent can read that session with `read_chat`. The transcript shows the
//! header as "From <title>" ([`display`]); the lead's line for it is the
//! engine's (`hive::lead_prompt`).

use std::ops::Range;

use crate::file_mentions::escape_mention_label;

/// The chip's link scheme.
pub const HIVE_MENTION_SCHEME: &str = "halterio-hive:";
/// How a handed-over message starts.
pub const HANDOFF_MARK: &str = "[Handed to you by the person";
/// A source title longer than this is cut.
pub const TITLE_CHARS: usize = 80;

const FROM: &str = " from Halterio chat “";
const CANVAS: &str = " in Halterio.";
const HEADER_END: &str = "]\n\n";

/// One bug chip in a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HiveMention {
    pub range: Range<usize>,
    /// The bug's session id.
    pub chat_id: String,
    /// Its name, without the `@`.
    pub name: String,
}

/// Bug ids are session ids: never a path, query or markup.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn clean_name(name: &str) -> String {
    let name = crate::view::single_line(name);
    let name = name.trim();
    if name.is_empty() {
        "New bug".into()
    } else {
        name.to_owned()
    }
}

/// `[@Scout](halterio-hive:<id>)`, or `None` for an id that isn't a plain
/// session id.
pub fn mention_link(name: &str, bug_chat_id: &str) -> Option<String> {
    valid_id(bug_chat_id).then(|| {
        format!(
            "[@{}]({HIVE_MENTION_SCHEME}{bug_chat_id})",
            escape_mention_label(&clean_name(name))
        )
    })
}

/// A chip's label as written, without its escapes: `None` for one that
/// [`mention_link`] wouldn't write.
fn unescape_label(raw: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next()? {
                escaped @ ('\\' | '[' | ']' | '`') => out.push(escaped),
                _ => return None,
            },
            '[' | ']' | '`' => return None,
            c if c.is_control() => return None,
            c => out.push(c),
        }
    }
    Some(out)
}

/// Every bug chip in `text`, in order. Only canonical chips count, never
/// escaped text, an image or a code example. The name is read from the
/// chip's source, not from what Markdown makes of it, so a bug named
/// `*nightly*` or `__init__ fixer` is still a chip.
pub fn mentions(text: &str) -> Vec<HiveMention> {
    if !text.contains(HIVE_MENTION_SCHEME) {
        return Vec::new();
    }
    use pulldown_cmark::{Event, Parser, Tag, TagEnd};
    let mut image_depth = 0;
    let mut found = Vec::new();
    for (event, range) in Parser::new(text).into_offset_iter() {
        match &event {
            Event::Start(Tag::Image { .. }) => image_depth += 1,
            Event::End(TagEnd::Image) => image_depth -= 1,
            _ => {}
        }
        if image_depth > 0 {
            continue;
        }
        let Event::Start(Tag::Link { dest_url, .. }) = event else {
            continue;
        };
        let Some(chat_id) = dest_url
            .strip_prefix(HIVE_MENTION_SCHEME)
            .filter(|id| valid_id(id))
        else {
            continue;
        };
        let source = &text[range.clone()];
        let tail = format!("]({HIVE_MENTION_SCHEME}{chat_id})");
        let Some(name) = source
            .strip_prefix("[@")
            .and_then(|inner| inner.strip_suffix(tail.as_str()))
            .and_then(unescape_label)
        else {
            continue;
        };
        if mention_link(&name, chat_id).as_deref() == Some(source) {
            found.push(HiveMention {
                range,
                chat_id: chat_id.to_owned(),
                name: clean_name(&name),
            });
        }
    }
    found
}

/// The bug a message is for: its first bug chip. One bug per message; a
/// second chip is only text.
pub fn mentioned_bug(text: &str) -> Option<HiveMention> {
    mentions(text).into_iter().next()
}

/// A source title as the header carries it: one line, no `]` (the header
/// ends at the first one), no `”` (the title ends there), at most
/// [`TITLE_CHARS`].
fn clean_title(title: &str) -> String {
    let kept: String = title.chars().filter(|c| !matches!(c, ']' | '”')).collect();
    let title = crate::view::single_line(&kept);
    if title.is_empty() {
        return "Untitled session".into();
    }
    if title.chars().count() <= TITLE_CHARS {
        return title;
    }
    let cut: String = title.chars().take(TITLE_CHARS - 1).collect();
    format!("{}…", cut.trim_end())
}

/// What the bug is sent: one header line, then `text` with each bug chip
/// as the bug's plain name. `source` is the session it came from (its title
/// and id), `None` from the new-session canvas. The caller expands paste and
/// cite cards first.
pub fn handoff_message(text: &str, source: Option<(&str, &str)>) -> String {
    let text = &plain_chips(text);
    let mut body = String::with_capacity(text.len());
    let mut at = 0;
    for mention in mentions(text) {
        body.push_str(&text[at..mention.range.start]);
        body.push_str(&mention.name);
        at = mention.range.end;
    }
    body.push_str(&text[at..]);
    let header = match source {
        Some((title, chat_id)) => {
            let short: String = chat_id.chars().take(8).collect();
            format!(
                "{HANDOFF_MARK}{FROM}{}” ({short}). Read that session with the Halterio \
`read_chat` tool, chat {chat_id}, if you need more.",
                clean_title(title)
            )
        }
        None => format!("{HANDOFF_MARK}{CANVAS}"),
    };
    format!("{header}{HEADER_END}{}", body.trim())
}

/// A hand-off is text only. A file chip is relative to the session it was
/// typed in and the bug's host would read it against its own folder, so it
/// goes as the plain path (the header names the session to read for its
/// folder); an attachment chip goes as its plain name, as an ordinary send
/// does with one that isn't attached.
fn plain_chips(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for link in crate::file_mentions::file_mention_links(text) {
        out.push_str(&text[at..link.range.start]);
        out.push_str(&link.path);
        if link.is_dir {
            out.push('/');
        }
        at = link.range.end;
    }
    out.push_str(&text[at..]);
    crate::attachment_mentions::attachment_mention_prompt(&out)
}

/// Whether `text` holds nothing but bug chips: nothing to hand over.
pub fn only_chips(text: &str) -> bool {
    let mut rest = String::with_capacity(text.len());
    let mut at = 0;
    for mention in mentions(text) {
        rest.push_str(&text[at..mention.range.start]);
        at = mention.range.end;
    }
    rest.push_str(&text[at..]);
    rest.trim().is_empty()
}

/// The header's source title (`None` from the canvas), and the body.
fn parse(text: &str) -> Option<(Option<&str>, &str)> {
    let (header, body) = text.strip_prefix(HANDOFF_MARK)?.split_once(HEADER_END)?;
    if header == CANVAS {
        return Some((None, body));
    }
    Some((Some(title_of(header)?), body))
}

fn title_of(header: &str) -> Option<&str> {
    let (title, _) = header.strip_prefix(FROM)?.split_once("” (")?;
    Some(title)
}

/// Whether `text` is a handed-over message.
pub fn is_handoff(text: &str) -> bool {
    parse(text).is_some()
}

/// A handed-over message as the person reads it in the transcript: "From
/// <title>", a blank line, the message (the message alone from the canvas).
/// `None` for any other text.
pub fn display(text: &str) -> Option<String> {
    match parse(text)? {
        (Some(title), body) => Some(format!("From {title}\n\n{body}")),
        (None, body) => Some(body.to_owned()),
    }
}

/// A handed-over message on one line, for a row's preview: "From <title>:
/// <message>". A preview cut before the header ends (the host keeps the
/// first 120 characters) reads "From <title>". `None` for any other text.
pub fn preview(text: &str) -> Option<String> {
    let line = match parse(text) {
        Some((Some(title), body)) => format!("From {title}: {body}"),
        Some((None, body)) => body.to_owned(),
        None => format!("From {}", cut_title(text.strip_prefix(HANDOFF_MARK)?)?),
    };
    Some(crate::view::single_line(&line))
}

/// The title of a header cut short (an older host keeps only the first 120
/// characters of a message): all of it when it ends in there, else what is
/// left and "…".
fn cut_title(header: &str) -> Option<String> {
    if let Some(title) = title_of(header) {
        return Some(title.to_owned());
    }
    let rest = header.strip_prefix(FROM)?.trim_end();
    (!rest.is_empty()).then(|| format!("{rest}…"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chip_names_its_bug_and_escapes_the_name() {
        assert_eq!(
            mention_link("Scout", "bug-1").unwrap(),
            "[@Scout](halterio-hive:bug-1)"
        );
        let odd = mention_link("Fix [v2]\nnow", "bug-2").unwrap();
        assert_eq!(odd, "[@Fix \\[v2\\] now](halterio-hive:bug-2)");
        let found = mentions(&format!("hi {odd}"));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "Fix [v2] now");
        assert_eq!(found[0].chat_id, "bug-2");
        assert!(mention_link("Scout", "../x").is_none());
        assert!(mention_link("Scout", "").is_none());
    }

    #[test]
    fn the_first_bug_chip_is_the_destination() {
        let text = "See [notes](halterio-file:docs/notes.md) and \
[@Scout](halterio-hive:bug-1), then [@Ant](halterio-hive:bug-2).";
        let bug = mentioned_bug(text).unwrap();
        assert_eq!(
            (bug.chat_id.as_str(), bug.name.as_str()),
            ("bug-1", "Scout")
        );
        assert_eq!(&text[bug.range.clone()], "[@Scout](halterio-hive:bug-1)");
        assert!(mentioned_bug("[notes](halterio-file:docs/notes.md)").is_none());
        // Not a chip: no `@`, an escaped link, code, a bad id.
        assert!(mentioned_bug("[Scout](halterio-hive:bug-1)").is_none());
        assert!(mentioned_bug("\\[@Scout\\](halterio-hive:bug-1)").is_none());
        assert!(mentioned_bug("`[@Scout](halterio-hive:bug-1)`").is_none());
        assert!(mentioned_bug("[@Scout](halterio-hive:a/b)").is_none());
    }

    #[test]
    fn the_message_says_where_it_came_from() {
        let sent = handoff_message(
            "[@Scout](halterio-hive:bug-1) look at the flaky test.\n",
            Some(("Fix login", "0123abcd-ef")),
        );
        assert_eq!(
            sent,
            "[Handed to you by the person from Halterio chat “Fix login” (0123abcd). Read that \
session with the Halterio `read_chat` tool, chat 0123abcd-ef, if you need more.]\n\n\
Scout look at the flaky test."
        );
        assert!(is_handoff(&sent));
        assert_eq!(
            display(&sent).unwrap(),
            "From Fix login\n\nScout look at the flaky test."
        );
        let canvas = handoff_message("Ask [@Scout](halterio-hive:bug-1) about it", None);
        assert_eq!(
            canvas,
            "[Handed to you by the person in Halterio.]\n\nAsk Scout about it"
        );
        assert!(is_handoff(&canvas));
        assert_eq!(display(&canvas).unwrap(), "Ask Scout about it");
    }

    #[test]
    fn a_title_can_t_break_the_header() {
        let sent = handoff_message("Go.", Some(("Fix ] the\nlogin ”now”", "c1")));
        assert!(
            sent.starts_with(
                "[Handed to you by the person from Halterio chat “Fix the login now” (c1)."
            ),
            "{sent}"
        );
        assert_eq!(display(&sent).unwrap(), "From Fix the login now\n\nGo.");
        let long = "a".repeat(200);
        let sent = handoff_message("Go.", Some((&long, "c1")));
        let title = display(&sent).unwrap();
        let title = title
            .strip_prefix("From ")
            .unwrap()
            .split('\n')
            .next()
            .unwrap();
        assert_eq!(title.chars().count(), TITLE_CHARS);
        assert!(title.ends_with('…'));
        assert_eq!(
            display(&handoff_message("Go.", Some(("  ", "c1")))).unwrap(),
            "From Untitled session\n\nGo."
        );
    }

    #[test]
    fn other_messages_are_left_alone() {
        assert_eq!(display("Do it."), None);
        assert!(!is_handoff("Do it."));
        assert!(!is_handoff("[Handed to you by the person, they said]"));
        assert_eq!(display("[Message from Halterio chat x]\n\nhi"), None);
        assert_eq!(preview("Do it."), None);
    }

    #[test]
    fn a_row_s_preview_is_one_line() {
        let sent = handoff_message("Look at\nthis.", Some(("Fix login", "0123abcd-ef")));
        assert_eq!(preview(&sent).unwrap(), "From Fix login: Look at this.");
        assert_eq!(preview(&handoff_message("Go.", None)).unwrap(), "Go.");
        // Cut inside the header (the host keeps 120 characters): where it
        // came from, which the transcript never shows on its own.
        let cut: String = sent.chars().take(120).collect();
        assert_eq!(preview(&cut).unwrap(), "From Fix login");
        assert!(!is_handoff(&cut) && display(&cut).is_none());
        // A title that runs past the 120 characters: what is left of it.
        let long = format!("Refactor {}", "the session list ".repeat(4));
        let sent = handoff_message("Go.", Some((&long, "0123abcd-ef")));
        let cut: String = sent.chars().take(120).collect();
        let shown = preview(&cut).unwrap();
        assert!(
            shown.starts_with("From Refactor the session list"),
            "{shown}"
        );
        assert!(shown.ends_with('…') && !shown.contains('['), "{shown}");
    }

    #[test]
    fn a_name_markdown_reads_as_markup_is_still_a_chip() {
        for name in [
            "*nightly*",
            "__init__ fixer",
            "Fix **all** & <b>",
            "a\\b `c`",
        ] {
            let link = mention_link(name, "bug-9").unwrap();
            let bug = mentioned_bug(&format!("{link} go")).expect(name);
            assert_eq!(bug.name, name);
            assert_eq!(bug.chat_id, "bug-9");
            assert_eq!(
                handoff_message(&format!("{link} go"), None),
                format!("[Handed to you by the person in Halterio.]\n\n{name} go")
            );
        }
        // Not how a chip is written: an escape it never makes.
        assert!(mentioned_bug("[@\\*nightly\\*](halterio-hive:bug-9)").is_none());
    }

    #[test]
    fn other_chips_go_as_plain_text() {
        let file = crate::file_mentions::local_file_link("src/auth.rs", false);
        let folder = crate::file_mentions::local_file_link("src/web", true);
        let attachment = crate::attachment_mentions::attachment_mention_link(1, Some("notes.md"));
        let text =
            format!("[@Scout](halterio-hive:bug-1) look at {file}, {folder} and {attachment}");
        assert_eq!(
            handoff_message(&text, None),
            "[Handed to you by the person in Halterio.]\n\n\
Scout look at src/auth.rs, src/web/ and notes.md"
        );
    }

    #[test]
    fn a_chip_alone_is_nothing_to_hand_over() {
        assert!(only_chips("[@Scout](halterio-hive:bug-1) "));
        assert!(only_chips(
            " [@Scout](halterio-hive:bug-1)\n[@Ant](halterio-hive:bug-2)"
        ));
        assert!(!only_chips("[@Scout](halterio-hive:bug-1) go"));
    }
}
