//! A bug's own playbooks (H17, docs/design/hive.md §5): a procedure its crew
//! follows ("how we cut a release here"), written once by the lead and put
//! into a brief by Halterio when the brief names it on a line of its own
//! (`Playbook: release`), so a crew session on any computer gets it.
//!
//! A playbook is a skill file, `playbooks/<name>/SKILL.md` in the bug's home,
//! with skill front matter (`name`, `description`): what Halterio writes
//! ([`playbook_file`]) reads unchanged as a skill, so the person can install
//! one for every agent on a computer (Settings → Skills, the folder
//! `{home}/playbooks/<name>`). Halterio never installs one: a playbook reaches
//! a crew session through its brief, never through a skill root.

/// The folder of a bug's playbooks, in its home.
pub const PLAYBOOKS_DIR: &str = "playbooks";
/// A playbook's file, in its own folder (`playbooks/<name>/SKILL.md`).
pub const PLAYBOOK_FILE: &str = "SKILL.md";
/// How large one playbook may get: a brief inlines it.
pub const PLAYBOOK_MAX: usize = 8 * 1024;
/// How many playbooks one bug may keep.
pub const PLAYBOOKS_MAX: usize = 20;
/// How many playbooks one brief may carry, and how much of their text.
pub const BRIEF_PLAYBOOKS_MAX: usize = 3;
pub const BRIEF_PLAYBOOK_BYTES: usize = 12 * 1024;
/// How long the description Halterio writes may be, in characters.
pub const PLAYBOOK_DESCRIPTION_CHARS: usize = 200;

/// Whether `name` can name a playbook: 1–64 lowercase ASCII letters, digits
/// and `-`, starting with a letter or digit. A subset of what a skill's
/// folder may be called (`skills_manager::check_name`) and of an Agent
/// Skill's `name`, so the front matter's name is the folder's.
pub fn valid_playbook_name(name: &str) -> bool {
    let device = matches!(name, "con" | "prn" | "aux" | "nul")
        || (name.len() == 4
            && (name.starts_with("com") || name.starts_with("lpt"))
            && name.as_bytes()[3].is_ascii_digit());
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !name.starts_with('-')
        && !device
}

/// A playbook's file in its parts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlaybookParts {
    /// Whether the text starts with a closed `---` … `---` block that has a
    /// `name` or a `description`. Any other leading block (two horizontal
    /// rules, say) is body.
    pub front_matter: bool,
    /// Its front matter's `name`.
    pub name: Option<String>,
    /// Its front matter's `description`, on one line.
    pub description: Option<String>,
    /// What follows the front matter, without the blank lines it starts with.
    pub body: String,
}

/// `text` split as a playbook: the `name` and single-line `description` of a
/// leading `---` … `---` block (one pair of quotes taken off), and the body
/// after it. A text without a closed block, or whose block has neither a
/// `name` nor a `description` (a Markdown text that opens with two horizontal
/// rules), is all body, so nothing the lead wrote is dropped. Simpler than YAML on
/// purpose: it reads what [`playbook_file`] writes the way a YAML reader does
/// (the engine's tests hold the two to it).
pub fn playbook_parts(text: &str) -> PlaybookParts {
    let mut parts = PlaybookParts {
        body: text.to_owned(),
        ..PlaybookParts::default()
    };
    let mut rest = text;
    let Some(first) = next_line(&mut rest) else {
        return parts;
    };
    if first.trim() != "---" {
        return parts;
    }
    let (mut name, mut description) = (None, None);
    loop {
        let Some(line) = next_line(&mut rest) else {
            // Never closed: not front matter.
            return parts;
        };
        if line.trim() == "---" {
            break;
        }
        if let Some(value) = line.strip_prefix("name:") {
            name = Some(scalar(value));
        } else if let Some(value) = line.strip_prefix("description:") {
            description = Some(scalar(value));
        }
    }
    let name = name.filter(|name: &String| !name.is_empty());
    let description = description.filter(|description: &String| !description.is_empty());
    if name.is_none() && description.is_none() {
        // Not a skill's front matter: the lead's own text.
        return parts;
    }
    parts.front_matter = true;
    parts.name = name;
    parts.description = description;
    parts.body = rest.trim_start_matches(['\n', '\r']).to_owned();
    parts
}

/// The next line of `rest`, taking it off; `None` at the end.
fn next_line<'a>(rest: &mut &'a str) -> Option<&'a str> {
    if rest.is_empty() {
        return None;
    }
    let (line, after) = rest.split_once('\n').unwrap_or((rest, ""));
    *rest = after;
    Some(line.strip_suffix('\r').unwrap_or(line))
}

/// One front matter value: trimmed, one pair of quotes taken off, a double
/// quoted one's `\"` and `\\` read back.
fn scalar(value: &str) -> String {
    let value = value.trim();
    if let Some(inner) = value
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
    {
        let mut out = String::new();
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\'
                && let Some(next) = chars.next()
            {
                out.push(next);
            } else {
                out.push(c);
            }
        }
        return out.trim().to_owned();
    }
    if let Some(inner) = value
        .strip_prefix('\'')
        .and_then(|rest| rest.strip_suffix('\''))
    {
        return inner.replace("''", "'").trim().to_owned();
    }
    value.to_owned()
}

/// The description Halterio writes for a playbook whose text has none: its
/// first line that isn't a heading or blank (a list mark taken off), else
/// its first heading, else its name; one line, at most
/// [`PLAYBOOK_DESCRIPTION_CHARS`] characters.
fn description_for(name: &str, body: &str) -> String {
    let lines = || body.lines().map(str::trim).filter(|line| !line.is_empty());
    // A rule (`---`) or a bare list mark is no line of text: the next one is.
    let line = lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| line.trim_start_matches(['-', '*', ' ']).trim())
        .find(|line| !line.is_empty())
        .or_else(|| {
            lines()
                .find(|line| line.starts_with('#'))
                .map(|line| line.trim_start_matches('#').trim())
                .filter(|line| !line.is_empty())
        })
        .unwrap_or(name);
    // Control characters would break the YAML line.
    let line: String = line
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let line = line.trim();
    if line.chars().count() > PLAYBOOK_DESCRIPTION_CHARS {
        let mut cut: String = line.chars().take(PLAYBOOK_DESCRIPTION_CHARS - 1).collect();
        cut.truncate(cut.trim_end().len());
        cut.push('…');
        cut
    } else {
        line.to_owned()
    }
}

/// What a write of `text` to the playbook `name` saves: `text` itself when it
/// starts with front matter (whose `name`, if any, must be `name`), else
/// `text` under front matter Halterio writes:
/// `---\nname: <name>\ndescription: "<first line>"\n---\n\n<text>`.
pub fn playbook_file(name: &str, text: &str) -> Result<String, String> {
    if !valid_playbook_name(name) {
        return Err(PLAYBOOK_NAME_ERROR.into());
    }
    let text = text.trim_end();
    let parts = playbook_parts(text);
    if parts.front_matter {
        if let Some(other) = parts.name.as_deref()
            && other != name
        {
            return Err(format!(
                "Its front matter names the playbook “{other}”: use that `name`, or change it."
            ));
        }
        return Ok(format!("{text}\n"));
    }
    let body = text.trim_start_matches(['\n', '\r']);
    let description = description_for(name, body)
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    Ok(format!(
        "---\nname: {name}\ndescription: \"{description}\"\n---\n\n{body}\n"
    ))
}

/// The error for a name [`valid_playbook_name`] refuses.
pub const PLAYBOOK_NAME_ERROR: &str =
    "A playbook needs a `name` of lowercase letters, digits and -.";

/// The playbook a line of a brief names: the line, trimmed, is `Playbook:`
/// (any case) and one valid name, nothing else (the line or the name may sit
/// in one pair of backticks). `None` for any other line, which stays as typed.
pub fn playbook_name_in_line(line: &str) -> Option<&str> {
    let line = line.trim();
    let line = line
        .strip_prefix('`')
        .and_then(|rest| rest.strip_suffix('`'))
        .unwrap_or(line);
    let head = line.get(..9)?;
    if !head.eq_ignore_ascii_case("playbook:") {
        return None;
    }
    let name = line[9..].trim();
    let name = name
        .strip_prefix('`')
        .and_then(|rest| rest.strip_suffix('`'))
        .unwrap_or(name);
    valid_playbook_name(name).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playbook_names() {
        for name in ["release", "a", "0", "cut-a-release-2", &"a".repeat(64)] {
            assert!(valid_playbook_name(name), "{name:?}");
        }
        for name in [
            "",
            "Release",
            "../x",
            "a b",
            "-x",
            "a_b",
            "a.b",
            "a/b",
            "é",
            "nul",
            "com1",
            &"a".repeat(65),
        ] {
            assert!(!valid_playbook_name(name), "{name:?}");
        }
    }

    #[test]
    fn a_playbook_file_has_skill_front_matter() {
        let file = playbook_file(
            "release",
            "# Release\n\n- Bump the version.\n- Tag from main.\n\n",
        )
        .unwrap();
        assert_eq!(
            file,
            "---\nname: release\ndescription: \"Bump the version.\"\n---\n\n# Release\n\n- Bump the version.\n- Tag from main.\n"
        );
        let parts = playbook_parts(&file);
        assert!(parts.front_matter);
        assert_eq!(parts.name.as_deref(), Some("release"));
        assert_eq!(parts.description.as_deref(), Some("Bump the version."));
        assert_eq!(
            parts.body,
            "# Release\n\n- Bump the version.\n- Tag from main.\n"
        );

        // Quotes and backslashes are escaped, and read back.
        let file = playbook_file("quote", "Say \"ship it\" with C:\\path").unwrap();
        assert!(
            file.contains("description: \"Say \\\"ship it\\\" with C:\\\\path\"\n"),
            "{file}"
        );
        assert_eq!(
            playbook_parts(&file).description.as_deref(),
            Some("Say \"ship it\" with C:\\path")
        );

        // The description is the first line that isn't a heading, cut.
        let long = format!("# Heading\n\n{}\nsecond line", "word ".repeat(80));
        let description = playbook_parts(&playbook_file("long", &long).unwrap())
            .description
            .unwrap();
        assert_eq!(description.chars().count(), PLAYBOOK_DESCRIPTION_CHARS);
        assert!(description.ends_with("word…"));
        // Only headings: the first one; nothing at all: the name.
        let file = playbook_file("only", "# Cut a release\n").unwrap();
        assert_eq!(
            playbook_parts(&file).description.as_deref(),
            Some("Cut a release")
        );
        let file = playbook_file("empty", "").unwrap();
        assert_eq!(playbook_parts(&file).description.as_deref(), Some("empty"));

        // Front matter of the lead's own is kept; it must name this playbook.
        let own = "---\nname: release\ndescription: How we ship\n---\nBody\n";
        assert_eq!(playbook_file("release", own).unwrap(), own);
        let unnamed = "---\ndescription: How we ship\n---\nBody";
        assert_eq!(
            playbook_file("release", unnamed).unwrap(),
            format!("{unnamed}\n")
        );
        // A text that opens with two horizontal rules has no front matter:
        // Halterio writes its own above it, and nothing of it is dropped.
        let ruled = "---\nBefore you start: read CONTRIBUTING.md\n---\n1. Bump the version.";
        let file = playbook_file("release", ruled).unwrap();
        assert_eq!(
            file,
            "---\nname: release\ndescription: \"Before you start: read CONTRIBUTING.md\"\n---\n\n---\nBefore you start: read CONTRIBUTING.md\n---\n1. Bump the version.\n"
        );
        let parts = playbook_parts(&file);
        assert_eq!(parts.name.as_deref(), Some("release"));
        assert_eq!(parts.body, format!("{ruled}\n"));
        assert_eq!(
            playbook_file("release", "---\nname: deploy\n---\nBody").unwrap_err(),
            "Its front matter names the playbook “deploy”: use that `name`, or change it."
        );
        assert_eq!(
            playbook_file("Release", "x").unwrap_err(),
            PLAYBOOK_NAME_ERROR
        );
    }

    #[test]
    fn front_matter_is_read_only_when_closed() {
        let parts = playbook_parts("---\nname: x\nno end");
        assert!(!parts.front_matter);
        assert_eq!(parts.body, "---\nname: x\nno end");
        let parts = playbook_parts("---\nA rule, a line, a rule\n---\nBody");
        assert!(!parts.front_matter);
        assert_eq!(parts.name, None);
        assert_eq!(parts.body, "---\nA rule, a line, a rule\n---\nBody");
        let parts = playbook_parts("Just a body\n");
        assert!(!parts.front_matter);
        assert_eq!(parts.body, "Just a body\n");
        let parts = playbook_parts("---\r\nname: 'it''s'\r\ndescription:\r\n---\r\n\r\nBody");
        assert!(parts.front_matter);
        assert_eq!(parts.name.as_deref(), Some("it's"));
        assert_eq!(parts.description, None);
        assert_eq!(parts.body, "Body");
    }

    #[test]
    fn a_playbook_line_is_found_only_alone() {
        assert_eq!(playbook_name_in_line("Playbook: release"), Some("release"));
        assert_eq!(
            playbook_name_in_line("playbook:  release "),
            Some("release")
        );
        assert_eq!(playbook_name_in_line("  PLAYBOOK:release"), Some("release"));
        assert_eq!(
            playbook_name_in_line("`Playbook: release`"),
            Some("release")
        );
        assert_eq!(
            playbook_name_in_line("Playbook: `release`"),
            Some("release")
        );
        assert_eq!(playbook_name_in_line("Playbook: release now"), None);
        assert_eq!(playbook_name_in_line("See Playbook: release"), None);
        assert_eq!(playbook_name_in_line("Playbook: Release"), None);
        assert_eq!(playbook_name_in_line("Playbook:"), None);
        assert_eq!(playbook_name_in_line("Playbooks: release"), None);
        assert_eq!(playbook_name_in_line("Playbook: ../x"), None);
        assert_eq!(
            playbook_name_in_line("Pläybook: x"),
            None,
            "not a char boundary"
        );
    }
}
