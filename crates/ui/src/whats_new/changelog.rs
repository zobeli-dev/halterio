//! `CHANGELOG.md`, bundled into the build and read per `## <version>`
//! section, for the what's-new dialog and Settings → About → Release notes.
//!
//! Each section keeps its Markdown for the history, with links relative to
//! the repository made plain text (the repository is private, so they would
//! lead nowhere). The dialog reads each top-level bullet's bold lead and the
//! first sentence after it ([`Release::short_markdown`]); the paragraphs
//! before the bullets (the performance budget numbers) stay in the history
//! only.
//!
//! Plain `std`, no GPUI: the tests run against the real changelog.

use std::cmp::Ordering;
use std::sync::OnceLock;

/// The changelog as it was when this build was made.
pub const BUNDLED: &str = include_str!("../../../../CHANGELOG.md");

/// A release number, `MAJOR.MINOR.PATCH` with an optional `-pre` suffix.
/// A pre-release sorts before its release.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Option<String>,
}

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim().trim_start_matches('v');
        let (core, pre) = match text.split_once('-') {
            Some((core, pre)) if !pre.is_empty() => (core, Some(pre.to_owned())),
            Some(_) => return None,
            None => (text, None),
        };
        // Build metadata (`+…`) doesn't order.
        let core = core.split('+').next().unwrap_or(core);
        let mut parts = core.split('.');
        let mut number = || -> Option<u64> {
            let part = parts.next()?;
            if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            part.parse().ok()
        };
        let version = Self {
            major: number()?,
            minor: number()?,
            patch: number()?,
            pre,
        };
        parts.next().is_none().then_some(version)
    }

    /// The version this build was made as.
    pub fn running() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).expect("CARGO_PKG_VERSION is a version")
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if let Some(pre) = &self.pre {
            write!(f, "-{pre}")?;
        }
        Ok(())
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.pre, &other.pre) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => a.cmp(b),
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// One `## <version>` section.
#[derive(Debug, Clone)]
pub struct Release {
    pub version: Version,
    /// What follows the version on the heading line, such as
    /// "(not released)".
    pub note: Option<String>,
    /// The section's Markdown under its heading, relative links made plain.
    pub body: String,
    /// One per top-level bullet, in order.
    pub highlights: Vec<Highlight>,
}

/// A top-level bullet in its short form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Highlight {
    /// The bold lead, as a sentence of its own ("Cloud in two clicks."),
    /// or `None` when the bullet doesn't open with one.
    pub lead: Option<String>,
    /// The first sentence after the lead (or of the bullet, without one).
    pub first_sentence: Option<String>,
}

impl Release {
    /// The dialog's text: one bullet per highlight, its lead in bold and
    /// its first sentence.
    pub fn short_markdown(&self) -> String {
        let mut out = String::new();
        for highlight in &self.highlights {
            let line = match (&highlight.lead, &highlight.first_sentence) {
                (Some(lead), Some(sentence)) => format!("**{lead}** {sentence}"),
                (Some(lead), None) => format!("**{lead}**"),
                (None, Some(sentence)) => sentence.clone(),
                (None, None) => continue,
            };
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str("- ");
            out.push_str(&line);
            out.push('\n');
        }
        out
    }
}

/// Every section of `text`, in the order they appear (newest first). A
/// heading that doesn't start with a version is skipped.
pub fn parse(text: &str) -> Vec<Release> {
    let mut releases = Vec::new();
    let mut current: Option<(Version, Option<String>, Vec<&str>)> = None;
    let mut finish = |current: Option<(Version, Option<String>, Vec<&str>)>| {
        if let Some((version, note, lines)) = current {
            let body = plain_relative_links(lines.join("\n").trim());
            let highlights = top_level_bullets(&body)
                .iter()
                .map(|bullet| highlight(bullet))
                .collect();
            releases.push(Release {
                version,
                note,
                body,
                highlights,
            });
        }
    };
    let mut fence = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fence = !fence;
        }
        if !fence && let Some(heading) = line.strip_prefix("## ") {
            finish(current.take());
            let heading = heading.trim();
            let (number, rest) = heading.split_once(' ').unwrap_or((heading, ""));
            current = Version::parse(number).map(|version| {
                let rest = rest.trim();
                (
                    version,
                    (!rest.is_empty()).then(|| rest.to_owned()),
                    Vec::new(),
                )
            });
            continue;
        }
        if let Some((_, _, lines)) = current.as_mut() {
            lines.push(line);
        }
    }
    finish(current);
    releases
}

/// The bundled changelog, parsed once.
pub fn bundled() -> &'static [Release] {
    static RELEASES: OnceLock<Vec<Release>> = OnceLock::new();
    RELEASES.get_or_init(|| parse(BUNDLED))
}

/// The section for `version` exactly.
pub fn entry<'a>(releases: &'a [Release], version: &Version) -> Option<&'a Release> {
    releases.iter().find(|release| &release.version == version)
}

/// The releases up to and including `running`, newest first: the top
/// section can be newer than a development build.
pub fn history<'a>(releases: &'a [Release], running: &Version) -> Vec<&'a Release> {
    let mut history: Vec<&Release> = releases
        .iter()
        .filter(|release| &release.version <= running)
        .collect();
    history.sort_by(|a, b| b.version.cmp(&a.version));
    history
}

/// The first paragraph of each top-level `- ` bullet, its lines joined.
fn top_level_bullets(body: &str) -> Vec<String> {
    let mut bullets = Vec::new();
    let mut current: Option<String> = None;
    let mut fence = false;
    for line in body.lines() {
        if line.trim_start().starts_with("```") {
            fence = !fence;
            if let Some(text) = current.take() {
                bullets.push(text);
            }
            continue;
        }
        if fence {
            continue;
        }
        if let Some(text) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            if let Some(previous) = current.replace(text.trim().to_owned()) {
                bullets.push(previous);
            }
            continue;
        }
        let trimmed = line.trim();
        let continues = line.starts_with(' ') && !trimmed.is_empty() && !is_list_item(trimmed);
        match current.as_mut() {
            Some(text) if continues => {
                text.push(' ');
                text.push_str(trimmed);
            }
            // A blank line, a nested list or the next paragraph ends the
            // bullet's first paragraph.
            Some(_) => bullets.extend(current.take()),
            None => {}
        }
    }
    bullets.extend(current);
    bullets
}

fn is_list_item(line: &str) -> bool {
    if line.starts_with("- ") || line.starts_with("* ") || line.starts_with("+ ") {
        return true;
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    digits > 0
        && matches!(&line[digits..], rest if rest.starts_with(". ") || rest.starts_with(") "))
}

/// Characters that end a sentence.
fn is_terminator(c: char) -> bool {
    matches!(c, '.' | '!' | '?' | '…')
}

/// Characters that may close a sentence after its full stop.
fn is_closer(c: char) -> bool {
    matches!(c, '”' | '’' | '"' | '\'' | ')')
}

/// Whether `text` ends a sentence: its last character, past closing quotes
/// and brackets, is a full stop, `!`, `?`, `…` or `:`.
fn ends_sentence(text: &str) -> bool {
    text.trim_end()
        .trim_end_matches(is_closer)
        .chars()
        .next_back()
        .is_some_and(|c| is_terminator(c) || c == ':')
}

/// The text inside the `(…)` that opens `text`, and what follows it.
fn leading_parenthetical(text: &str) -> Option<(&str, &str)> {
    let rest = text.strip_prefix('(')?;
    let mut depth = 1usize;
    for (ix, c) in rest.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some((&rest[..ix], &rest[ix + 1..]));
                }
            }
            _ => {}
        }
    }
    None
}

/// A bullet's short form. The lead counts only when it is a sentence of
/// its own: it ends in a full stop (or `!`, `?`, `:`) inside the bold, just
/// after it, or right after a parenthetical that follows it, as in
/// `**Halterio in a browser** ([design](…)). A new web app…`.
fn highlight(bullet: &str) -> Highlight {
    let whole = || Highlight {
        lead: None,
        first_sentence: first_sentence(bullet),
    };
    let Some(after_open) = bullet.strip_prefix("**") else {
        return whole();
    };
    let Some(close) = after_open.find("**") else {
        return whole();
    };
    let lead = after_open[..close].trim();
    let mut rest = after_open[close + 2..].trim_start();
    if lead.is_empty() {
        return whole();
    }
    let lead = if ends_sentence(lead) {
        lead.to_owned()
    } else if let Some(after) = after_open[close + 2..].strip_prefix(['.', ':']) {
        // `**Lead**. More…`
        rest = after.trim_start();
        format!("{lead}.")
    } else {
        // `**Lead** (links).` — the parenthetical is left out of the short
        // form; the history keeps it.
        let Some((_, after)) = leading_parenthetical(rest) else {
            return whole();
        };
        let Some(after) = after.strip_prefix(['.', ':']) else {
            return whole();
        };
        rest = after.trim_start();
        format!("{lead}.")
    };
    Highlight {
        lead: Some(lead),
        first_sentence: first_sentence(rest),
    }
}

/// The first sentence of `text`: up to the first full stop, `!`, `?` or `…`
/// outside code, brackets and quotes that is followed by a space and a word
/// that doesn't start in lower case (so "e.g. this" doesn't end one), or
/// all of `text` when none does. Bold that the sentence opens is closed in
/// it.
pub fn first_sentence(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut code = false;
    let mut depth = 0usize;
    let mut bold = false;
    let mut ix = 0;
    while ix < chars.len() {
        let (_, c) = chars[ix];
        if c == '`' {
            code = !code;
            ix += 1;
            continue;
        }
        if code {
            ix += 1;
            continue;
        }
        if c == '*' && chars.get(ix + 1).is_some_and(|&(_, next)| next == '*') {
            bold = !bold;
            ix += 2;
            continue;
        }
        match c {
            '(' | '[' | '“' => depth += 1,
            ')' | ']' | '”' => depth = depth.saturating_sub(1),
            _ => {}
        }
        if depth == 0 && is_terminator(c) {
            // Past the full stop: closing quotes and the bold's end.
            let mut end = ix + 1;
            while chars.get(end).is_some_and(|&(_, c)| is_closer(c)) {
                end += 1;
            }
            let mut closes_bold = false;
            if bold
                && chars.get(end).is_some_and(|&(_, c)| c == '*')
                && chars.get(end + 1).is_some_and(|&(_, c)| c == '*')
            {
                end += 2;
                closes_bold = true;
            }
            let at_end = end >= chars.len();
            let followed_by_space = chars.get(end).is_some_and(|&(_, c)| c.is_whitespace());
            if (at_end || followed_by_space) && (!bold || closes_bold) {
                let next_word = chars[end..]
                    .iter()
                    .map(|&(_, c)| c)
                    .find(|c| !c.is_whitespace());
                if next_word.is_none_or(|c| !c.is_lowercase()) {
                    let byte_end = chars.get(end).map_or(text.len(), |&(byte, _)| byte);
                    return Some(text[..byte_end].trim().to_owned());
                }
            }
        }
        ix += 1;
    }
    let mut sentence = text.to_owned();
    if bold {
        sentence.push_str("**");
    }
    Some(sentence)
}

/// `text` with every Markdown link whose target isn't absolute (`docs/…`,
/// `../x.md`, `#anchor`) replaced by its label. `https://` and other
/// `scheme:` links, images and code are left alone.
pub fn plain_relative_links(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut fence = false;
    for (n, line) in text.split('\n').enumerate() {
        if n > 0 {
            out.push('\n');
        }
        if line.trim_start().starts_with("```") {
            fence = !fence;
            out.push_str(line);
            continue;
        }
        if fence {
            out.push_str(line);
        } else {
            plain_line(line, &mut out);
        }
    }
    out
}

fn plain_line(line: &str, out: &mut String) {
    let mut rest = line;
    while let Some(ix) = rest.find(['`', '[']) {
        let (before, from) = rest.split_at(ix);
        out.push_str(before);
        if from.starts_with('`') {
            // A code span: copy through its closing run of backticks.
            let ticks = from.bytes().take_while(|&b| b == b'`').count();
            let fence = &from[..ticks];
            match from[ticks..].find(fence) {
                Some(close) => {
                    let end = ticks + close + ticks;
                    out.push_str(&from[..end]);
                    rest = &from[end..];
                }
                None => {
                    out.push_str(from);
                    rest = "";
                }
            }
            continue;
        }
        let image = before.ends_with('!');
        match link_at(from) {
            Some((label, target, len)) if !image && !is_absolute(target) => {
                let mut label_out = String::new();
                plain_line(label, &mut label_out);
                out.push_str(&label_out);
                rest = &from[len..];
            }
            Some((_, _, len)) => {
                out.push_str(&from[..len]);
                rest = &from[len..];
            }
            None => {
                out.push('[');
                rest = &from[1..];
            }
        }
    }
    out.push_str(rest);
}

/// `[label](target)` at the start of `text`: its label, target and length.
fn link_at(text: &str) -> Option<(&str, &str, usize)> {
    let mut depth = 0usize;
    let mut label_end = None;
    for (ix, c) in text.char_indices() {
        match c {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    label_end = Some(ix);
                    break;
                }
            }
            _ => {}
        }
    }
    let label_end = label_end?;
    let after = text[label_end + 1..].strip_prefix('(')?;
    let mut depth = 1usize;
    for (ix, c) in after.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    let target = &after[..ix];
                    let len = label_end + 2 + ix + 1;
                    return Some((&text[1..label_end], target, len));
                }
            }
            _ => {}
        }
    }
    None
}

fn is_absolute(target: &str) -> bool {
    let target = target.trim().trim_start_matches('<');
    let Some((scheme, _)) = target.split_once(':') else {
        return false;
    };
    !scheme.is_empty()
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

#[cfg(test)]
mod tests {
    // The short form every release from `STRICT_FROM` on has to fit, because
    // the what's-new dialog shows each top-level bullet's bold lead and the
    // first sentence after it:
    //
    // - Every top-level bullet opens with a bold lead that is a sentence of
    //   its own: `- **Cloud in two clicks.** Pick Cloud…`. The full stop
    //   (or `!`, `?`, `:`) goes inside the bold, just after it
    //   (`- **One page for all your usage**. Settings…`), or after a
    //   parenthetical link that follows the lead: `- **Halterio in a
    //   browser** ([design](docs/design/web-app.md)). A new web app…`.
    // - At least one sentence follows the lead, and the first one reads on
    //   its own: it is all the dialog shows of the bullet.
    // - Paragraphs before the bullets (the performance budget) are fine;
    //   they stay out of the dialog.
    //
    // A new entry that doesn't fit fails `every_release_fits_the_short_form`.
    use super::*;

    /// The first release written in the short form. Older sections are in
    /// the history, never in the dialog.
    const STRICT_FROM: Version = Version {
        major: 0,
        minor: 5,
        patch: 0,
        pre: None,
    };

    /// Published bullets that don't fit, by version and the start of the
    /// bullet. The dialog shows their first sentence whole. Don't add to
    /// this: write new entries in the short form.
    const KNOWN_MISFITS: &[(&str, &str)] = &[(
        "0.5.0",
        "**The Actions panel says when a project's computer is offline**, instead of",
    )];

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    #[test]
    fn every_section_of_the_changelog_parses() {
        // Between releases the top section is `## Unreleased`: `parse` skips
        // it, so it is in no build's history until it gets its version.
        let headings = BUNDLED
            .lines()
            .filter(|line| line.starts_with("## ") && line.trim_end() != "## Unreleased")
            .count();
        let releases = parse(BUNDLED);
        assert_eq!(releases.len(), headings, "a `## ` heading isn't a version");
        assert!(releases.iter().any(|r| r.version == v("0.6.0")));
        for pair in releases.windows(2) {
            assert!(
                pair[0].version > pair[1].version,
                "{} is above {}: newest first",
                pair[0].version,
                pair[1].version
            );
        }
        for release in &releases {
            assert!(!release.body.is_empty(), "{} is empty", release.version);
            assert!(
                !release.body.contains("](docs/") && !release.body.contains("](../"),
                "{} keeps a relative link",
                release.version
            );
        }
        let unreleased = releases.iter().find(|r| r.version == v("0.1.0")).unwrap();
        assert_eq!(unreleased.note.as_deref(), Some("(not released)"));
    }

    #[test]
    fn every_release_fits_the_short_form() {
        let releases = parse(BUNDLED);
        let mut checked = 0;
        for release in releases.iter().filter(|r| r.version >= STRICT_FROM) {
            assert!(
                !release.highlights.is_empty(),
                "{} has no bullets",
                release.version
            );
            for (n, highlight) in release.highlights.iter().enumerate() {
                let bullet = n + 1;
                if highlight.lead.is_none()
                    && KNOWN_MISFITS.iter().any(|(version, start)| {
                        release.version.to_string() == *version
                            && highlight
                                .first_sentence
                                .as_deref()
                                .is_some_and(|s| s.starts_with(start))
                    })
                {
                    continue;
                }
                let lead = highlight.lead.as_deref().unwrap_or_else(|| {
                    panic!(
                        "{} bullet {bullet} has no bold lead that is a sentence of its own",
                        release.version
                    )
                });
                assert!(
                    ends_sentence(lead),
                    "{} bullet {bullet}: {lead}",
                    release.version
                );
                let sentence = highlight.first_sentence.as_deref().unwrap_or_else(|| {
                    panic!(
                        "{} bullet {bullet} ({lead}) has nothing after its lead",
                        release.version
                    )
                });
                assert!(
                    ends_sentence(sentence),
                    "{} bullet {bullet} ({lead}): its first sentence doesn't end: {sentence}",
                    release.version
                );
                assert_eq!(
                    sentence.matches("**").count() % 2,
                    0,
                    "{} bullet {bullet}: unbalanced bold in {sentence}",
                    release.version
                );
                assert_eq!(
                    sentence.matches('`').count() % 2,
                    0,
                    "{} bullet {bullet}: unbalanced code in {sentence}",
                    release.version
                );
                checked += 1;
            }
        }
        assert!(checked > 60, "only {checked} bullets checked");
    }

    #[test]
    fn the_060_dialog_reads_lead_and_first_sentence() {
        let releases = parse(BUNDLED);
        let release = entry(&releases, &v("0.6.0")).unwrap();
        let first = &release.highlights[0];
        assert_eq!(first.lead.as_deref(), Some("Cloud in two clicks."));
        assert_eq!(
            first.first_sentence.as_deref(),
            Some(
                "Pick Cloud and a repository in the composer, then send: when you have no \
                 Cloud computer yet, your first Cloud send sets one up at your plan’s default \
                 size, and the session shows “Setting up Cloud computer” until it’s ready."
            )
        );
        let short = release.short_markdown();
        assert!(short.starts_with("- **Cloud in two clicks.** Pick Cloud"));
        // The budget paragraph is history only.
        assert!(!short.contains("Performance budget"));
        assert!(release.body.contains("Performance budget"));
        // A lead whose full stop follows its link.
        let customize = release
            .highlights
            .iter()
            .find(|h| h.lead.as_deref() == Some("Agents can customize Halterio's window."))
            .unwrap();
        assert!(
            customize
                .first_sentence
                .as_deref()
                .unwrap()
                .starts_with("Ask an agent")
        );
        assert!(
            release
                .body
                .contains("**Agents can customize Halterio's window** (guide).")
        );
    }

    #[test]
    fn history_stops_at_the_running_version() {
        let releases = parse(BUNDLED);
        let upto = history(&releases, &v("0.5.1"));
        assert_eq!(upto[0].version, v("0.5.1"));
        assert!(upto.iter().all(|r| r.version <= v("0.5.1")));
        assert_eq!(upto.last().unwrap().version, v("0.1.0"));
        // A development build before 0.7.0 doesn't list it.
        let text = "## 0.7.0\n\n- **New.** Thing.\n\n## 0.6.0\n\n- **Old.** Thing.\n";
        let releases = parse(text);
        let dev = history(&releases, &v("0.7.0-dev"));
        assert_eq!(dev.len(), 1);
        assert_eq!(dev[0].version, v("0.6.0"));
    }

    #[test]
    fn versions_order_like_releases() {
        assert!(v("0.10.0") > v("0.9.9"));
        assert!(v("1.0.0") > v("1.0.0-rc.1"));
        assert!(v("v0.6.0") == v("0.6.0"));
        assert_eq!(Version::parse("0.6"), None);
        assert_eq!(Version::parse("Unreleased"), None);
        assert_eq!(Version::parse("0.6.0.1"), None);
        assert_eq!(v("0.7.0-dev").to_string(), "0.7.0-dev");
        assert_eq!(Version::running().to_string(), env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn short_form_of_made_up_bullets() {
        let text = "## 1.2.0\n\nIntro with a [link](docs/x.md).\n\n\
                    - **One.** First, e.g. this one. Second.\n\
                    - **Two** ([design](docs/two.md)). After the link.\n  More of it.\n\
                    - **Three?** Uses `a. B` code. Then.\n\
                    - **Four.** Ends in **bold.** Next.\n\
                    - **Five.** Says “Hi. There” and stops\n  - nested. Not read.\n\
                    - Plain bullet. Second.\n\
                    - **Six** is mid-sentence. Next.\n";
        let releases = parse(text);
        let got: Vec<(Option<&str>, Option<&str>)> = releases[0]
            .highlights
            .iter()
            .map(|h| (h.lead.as_deref(), h.first_sentence.as_deref()))
            .collect();
        assert_eq!(
            got,
            vec![
                (Some("One."), Some("First, e.g. this one.")),
                (Some("Two."), Some("After the link.")),
                (Some("Three?"), Some("Uses `a. B` code.")),
                (Some("Four."), Some("Ends in **bold.**")),
                (Some("Five."), Some("Says “Hi. There” and stops")),
                (None, Some("Plain bullet.")),
                (None, Some("**Six** is mid-sentence.")),
            ]
        );
        assert_eq!(releases[0].body.lines().nth(0), Some("Intro with a link."));
    }

    #[test]
    fn relative_links_become_plain_and_absolute_ones_stay() {
        assert_eq!(
            plain_relative_links(
                "See [the guide](docs/guide.md#a) and [site](https://halterio.com) or \
                 [anchor](#x), `[code](docs/y.md)`, ![img](docs/i.png), [x] alone."
            ),
            "See the guide and [site](https://halterio.com) or anchor, \
             `[code](docs/y.md)`, ![img](docs/i.png), [x] alone."
        );
        assert_eq!(
            plain_relative_links("[mail](mailto:a@b.c) [up](../README.md)"),
            "[mail](mailto:a@b.c) up"
        );
        assert_eq!(
            plain_relative_links("```\n[keep](docs/x.md)\n```\n[drop](docs/x.md)"),
            "```\n[keep](docs/x.md)\n```\ndrop"
        );
    }
}
