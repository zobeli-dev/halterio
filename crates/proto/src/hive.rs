//! The Hive (docs/design/hive.md): long-lived lead sessions, each with a bug
//! for a face. A bug is an ordinary top-level session plus one row here; the
//! sessions it starts are its crew (they name it in `parentChatId`).
//!
//! It is account-wide, in the synced registry's `preferences` rows
//! (`hive:<chatId>` with `species`, `spaceIds`, `githubRepos`, `createdAt`,
//! `member`, `pullRequestNews`, `purpose`, `tidyNotes`), so
//! every device shows the same Hive. Any device may write a row. Leaving the
//! Hive writes `member: false` rather than deleting the row, so a later change
//! from another device still wins.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

mod answers;
mod purpose;
pub use answers::*;
pub use purpose::*;
mod playbook;
pub use playbook::*;
// H13: a bug's other conversations.
mod thread;
pub use thread::*;
pub mod templates;
mod edit;
pub use edit::*;
// H19: what else a person can do with a "Needs you" line.
mod needs;
pub use needs::*;
// H20: one number a bug is trying to move.
mod outcome;
pub use outcome::*;
mod outcome_work;
pub use outcome_work::*;
// H22: a bug asks another bug.
mod ask;
pub use ask::*;
// H18: templates of the person's own.
pub mod own_templates;
mod upkeep;
mod journal;
pub use journal::*;
pub use upkeep::*;

/// Prefix of the per-session `preferences` rows (`hive:<chatId>`).
pub const HIVE_PREFIX: &str = "hive:";

/// How many other projects a bug may list besides its session's own. A row
/// is an index entry (16 KiB an op at the edge), never a document.
pub const MAX_EXTRA_SPACES: usize = 32;

/// The face a bug wears. It is only a face: it changes nothing about how the
/// session behaves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum Species {
    #[default]
    Ant,
    Bee,
    Ladybug,
    Beetle,
    Firefly,
    Dragonfly,
    Moth,
    Spider,
    Mantis,
}

impl Species {
    pub const ALL: [Self; 9] = [
        Self::Ant,
        Self::Bee,
        Self::Ladybug,
        Self::Beetle,
        Self::Firefly,
        Self::Dragonfly,
        Self::Moth,
        Self::Spider,
        Self::Mantis,
    ];

    /// The wire name, as stored in the `species` field.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ant => "ant",
            Self::Bee => "bee",
            Self::Ladybug => "ladybug",
            Self::Beetle => "beetle",
            Self::Firefly => "firefly",
            Self::Dragonfly => "dragonfly",
            Self::Moth => "moth",
            Self::Spider => "spider",
            Self::Mantis => "mantis",
        }
    }

    /// A stored name. An unknown one (a species a newer app added) reads as
    /// the default, so the bug still shows.
    pub fn parse(name: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|species| species.as_str() == name)
            .unwrap_or_default()
    }

    /// The name people read.
    pub fn label(self) -> &'static str {
        match self {
            Self::Ant => "Ant",
            Self::Bee => "Bee",
            Self::Ladybug => "Ladybug",
            Self::Beetle => "Beetle",
            Self::Firefly => "Firefly",
            Self::Dragonfly => "Dragonfly",
            Self::Moth => "Moth",
            Self::Spider => "Spider",
            Self::Mantis => "Mantis",
        }
    }
}

impl From<String> for Species {
    fn from(name: String) -> Self {
        Self::parse(&name)
    }
}

impl From<Species> for String {
    fn from(species: Species) -> Self {
        species.as_str().to_owned()
    }
}

/// Columns and rows of a face's dot matrix; the middle column is the centre
/// line.
pub const FACE_CELLS: usize = 9;

/// The left half of each row of `species`' face (docs/design/hive.md §3),
/// columns 0 to 4 (4 is the centre line): `X` body, `x` deep (stripes and
/// seams), `o` limb (legs, wings, antennae), `G` glow, `.` off. The right half
/// mirrors it. The desktop, the web app and the phones all draw from these.
pub const fn face_rows(species: Species) -> [&'static str; FACE_CELLS] {
    match species {
        Species::Ant => [
            ".o...", "..o..", "...XX", "o...X", ".o.XX", "..o.X", ".o.XX", "o.XXX", "...XX",
        ],
        Species::Bee => [
            "..o..", "...XX", "oo.XX", "ooXXX", "o.xxx", "..XXX", "..xxx", "...XX", "....x",
        ],
        Species::Ladybug => [
            "..o..", "...XX", "..XXx", "oXxXx", ".XXXx", "oXXxx", ".XxXx", "o.XXx", "...Xx",
        ],
        Species::Beetle => [
            "..XX.", "..X..", "...XX", "o.XXX", ".oXXx", "..XXx", ".oXXx", "o.XXx", "...Xx",
        ],
        Species::Firefly => [
            ".o...", "..o..", "...XX", "..XXX", ".oXXx", "..XXx", ".o.XX", "...GG", "...GG",
        ],
        Species::Dragonfly => [
            "...XX", "....X", "ooooX", "....X", ".oooX", "....X", "....X", "....X", "....X",
        ],
        Species::Moth => [
            "..o..", "oo..X", "ooo.X", "ooooX", ".oooX", "..ooX", ".oo.X", ".o..X", ".....",
        ],
        Species::Spider => [
            "o....", ".o.o.", "..oXX", "ooXXX", "..XXX", "ooXXX", "..oXX", ".o.o.", "o....",
        ],
        Species::Mantis => [
            "..X..", "...XX", "o...X", "o.o.X", ".o.XX", "...XX", "..oXX", ".o.XX", "....X",
        ],
    }
}

/// The species' hue, in degrees.
pub fn face_hue(species: Species) -> f32 {
    match species {
        Species::Ant => 18.0,
        Species::Bee => 44.0,
        Species::Ladybug => 356.0,
        Species::Beetle => 168.0,
        Species::Firefly => 96.0,
        Species::Dragonfly => 192.0,
        Species::Moth => 262.0,
        Species::Spider => 228.0,
        Species::Mantis => 132.0,
    }
}

/// One colour as hue (degrees), saturation, lightness and alpha, each 0 to 1
/// but the hue.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hsla {
    pub h: f32,
    pub s: f32,
    pub l: f32,
    pub a: f32,
}

const fn hsla(h: f32, s: f32, l: f32, a: f32) -> Hsla {
    Hsla { h, s, l, a }
}

/// A face's colours on dark or on light.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FacePalette {
    pub body: Hsla,
    pub deep: Hsla,
    pub limb: Hsla,
    pub glow: Hsla,
    /// The tile the face sits on.
    pub plate: Hsla,
}

/// The hues the dialog offers for a face of any species: the species' own,
/// round the wheel.
pub const FACE_HUES: [u16; 9] = [18, 44, 96, 132, 168, 192, 228, 262, 356];

/// `hue` as a row keeps it: a whole degree, 0 to 359. `None` for anything
/// else, which is the species' own.
pub fn clean_hue(hue: i64) -> Option<u16> {
    u16::try_from(hue).ok().filter(|hue| *hue < 360)
}

/// `species`' colours: its own hue, with its own tones on dark and on light.
pub fn face_palette(species: Species, dark: bool) -> FacePalette {
    face_palette_in(species, None, dark)
}

/// [`face_palette`] in the hue the person picked, else the species' own.
pub fn face_palette_in(species: Species, hue: Option<u16>, dark: bool) -> FacePalette {
    let h = hue.map_or_else(|| face_hue(species), f32::from);
    if dark {
        FacePalette {
            body: hsla(h, 0.78, 0.62, 1.0),
            deep: hsla(h, 0.60, 0.40, 1.0),
            limb: hsla(h, 0.70, 0.74, 0.62),
            glow: hsla(48.0, 1.0, 0.62, 1.0),
            plate: hsla(h, 0.60, 0.50, 0.16),
        }
    } else {
        FacePalette {
            body: hsla(h, 0.72, 0.42, 1.0),
            deep: hsla(h, 0.66, 0.28, 1.0),
            limb: hsla(h, 0.60, 0.46, 0.58),
            glow: hsla(40.0, 1.0, 0.46, 1.0),
            plate: hsla(h, 0.62, 0.46, 0.14),
        }
    }
}

/// One bug, as the sidebar preferences publish it. Its name is its session's
/// title.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HiveBug {
    pub session_id: String,
    pub species: Species,
    /// The other projects it works in, besides its session's own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub space_ids: Vec<String>,
    /// GitHub repositories it works in that no project here covers yet
    /// (`owner/name`): a Cloud computer clones one when a session starts on it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub github_repos: Vec<String>,
    /// When it joined: the Hive lists the oldest first, so a new bug never
    /// moves the others.
    pub created_at: DateTime<Utc>,
    /// Whether news about its crew's pull requests (checks, reviews, a merge)
    /// wakes it on its own (H4). On unless the person turned it off.
    #[serde(default = "news_on", skip_serializing_if = "is_on")]
    pub pull_request_news: bool,
    /// What it is for, one line (H6, [`clean_purpose`]). `None` until the
    /// person or the bug says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    /// Paused by the person (H11): its crew's reports and pull request news
    /// wait on its host, its timers skip. Any device may set it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
    /// How many of those wait for it, as its host last counted them. Only
    /// the bug's host writes it.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub held: u32,
    /// Its host shortens `NOTES.md` some nights (H14, [`TIDY_MIN_BYTES`]).
    /// Off unless the person turned it on for this bug.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tidy_notes: bool,
    /// The face's colour, when the person picked one of its own (H18,
    /// [`face_palette_in`]). `None` is the species'.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hue: Option<u16>,
    /// The template it was made from (H7): a built-in one's id
    /// ([`templates::find`]) or one of the person's own. A view offers its
    /// starters with the bug's first message (H18).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
}

fn is_zero(count: &u32) -> bool {
    *count == 0
}

/// What a paused bug's row says: "Paused", or "Paused · 3 waiting" when
/// things wait for it to be resumed.
pub fn paused_line(held: u32) -> String {
    if held == 0 {
        "Paused".to_owned()
    } else {
        format!("Paused · {held} waiting")
    }
}

fn news_on() -> bool {
    true
}

fn is_on(on: &bool) -> bool {
    *on
}

/// Why a bug can't settle, naming it: a bug in the Hive is a long-lived
/// teammate, so the engine refuses `setChatArchived` for one and the apps
/// offer no Settle (docs/design/hive.md §2).
pub fn settle_refusal(name: Option<&str>) -> String {
    match name.map(str::trim).filter(|name| !name.is_empty()) {
        Some(name) => format!(
            "{name} is in the Hive, and a bug doesn’t settle. Take it out of the Hive first."
        ),
        None => "This session is in the Hive, and a bug doesn’t settle. Take it out of the Hive \
first."
            .to_owned(),
    }
}

/// `session_id`'s bug, if it is in the Hive.
pub fn bug<'a>(bugs: &'a [HiveBug], session_id: &str) -> Option<&'a HiveBug> {
    bugs.iter().find(|bug| bug.session_id == session_id)
}

/// `space_ids` as a row keeps them: no blanks, no repeats, not the session's
/// own project, at most [`MAX_EXTRA_SPACES`].
pub fn clean_space_ids(space_ids: &[String], own: Option<&str>) -> Vec<String> {
    let mut clean: Vec<String> = Vec::new();
    for id in space_ids {
        let id = id.trim();
        if id.is_empty() || Some(id) == own || clean.iter().any(|seen| seen == id) {
            continue;
        }
        clean.push(id.to_owned());
        if clean.len() == MAX_EXTRA_SPACES {
            break;
        }
    }
    clean
}

/// Whether `name` reads as a GitHub repository, `owner/name`.
fn is_github_repo(name: &str) -> bool {
    let part = |part: &str| {
        !part.is_empty()
            && part.len() <= 100
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    };
    match name.split_once('/') {
        Some((owner, repo)) => part(owner) && part(repo),
        None => false,
    }
}

/// `repos` as a row keeps them: `owner/name` only, no repeats (GitHub names
/// ignore case), at most [`MAX_EXTRA_SPACES`].
pub fn clean_github_repos(repos: &[String]) -> Vec<String> {
    let mut clean: Vec<String> = Vec::new();
    for repo in repos {
        let repo = repo.trim();
        if !is_github_repo(repo) || clean.iter().any(|seen| seen.eq_ignore_ascii_case(repo)) {
            continue;
        }
        clean.push(repo.to_owned());
        if clean.len() == MAX_EXTRA_SPACES {
            break;
        }
    }
    clean
}

/// The digest a bug keeps in its home: what needs the person, and what's
/// new, a line each (docs/design/hive.md §5). A digest made before H12 may
/// still have an "In progress" section; only "Needs you" is read.
pub const DIGEST_FILE: &str = "DIGEST.md";

/// How many "Needs you" items a bug publishes, and how long each may be. The
/// row is an index entry (16 KiB an op at the edge), never a document.
pub const MAX_NEEDS: usize = 8;
pub const NEED_CHARS: usize = 200;

/// What needs the person, as one bug's digest says it. Its host publishes
/// it in the bug's row whenever the digest changes, so every device can show
/// it and ring for it without reading the file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HiveNeeds {
    pub session_id: String,
    /// A line each, as the digest's "Needs you" section has them.
    pub items: Vec<String>,
    /// When its host last changed them.
    pub updated_at: DateTime<Utc>,
    /// Which of the bug's conversations listed each item (H13), beside
    /// `items`: the bug's own session id, or another conversation's. Empty
    /// when all are the bug's own ([`need_from`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub from: Vec<String>,
    /// The items the person put off or let go (H19). A view counts and
    /// lists [`open_needs`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub snoozed: Vec<NeedSnooze>,
}

/// `session_id`'s items, empty when nothing needs the person. All of them,
/// the ones put off too: what the bug's host publishes. A view asks
/// [`open_needs`].
pub fn needs<'a>(all: &'a [HiveNeeds], session_id: &str) -> &'a [String] {
    all.iter()
        .find(|needs| needs.session_id == session_id)
        .map_or(&[], |needs| needs.items.as_slice())
}

/// Whether a line under "Needs you" only says there's nothing there.
fn says_nothing(line: &str) -> bool {
    let words: String = line
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect::<String>()
        .to_lowercase();
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    matches!(
        words.as_str(),
        "" | "none"
            | "nothing"
            | "nothing yet"
            | "nothing now"
            | "nothing right now"
            | "nothing needs you"
            | "nothing needs you right now"
            | "nothing needs you now"
            | "nothing for you"
            | "nothing for now"
            | "na"
            | "none yet"
            | "none right now"
    )
}

/// `items` as a row keeps them: a line each, no list marks, no blanks or
/// repeats, nothing that only says "none", at most [`MAX_NEEDS`] of at most
/// [`NEED_CHARS`] characters (answers in brackets kept whole: [`need_line`]).
pub fn clean_needs(items: &[String]) -> Vec<String> {
    let mut clean: Vec<String> = Vec::new();
    for item in items {
        let line = item.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut line = line.as_str();
        loop {
            let trimmed = line
                .trim_start_matches(['-', '*', '+', '•', ' '])
                .trim_start_matches("[ ]")
                .trim_start_matches("[x]")
                .trim_start();
            // "1." or "2)" numbering.
            let digits = trimmed.chars().take_while(char::is_ascii_digit).count();
            let trimmed =
                if digits > 0 && matches!(trimmed[digits..].chars().next(), Some('.' | ')')) {
                    trimmed[digits + 1..].trim_start()
                } else {
                    trimmed
                };
            if trimmed.len() == line.len() {
                break;
            }
            line = trimmed;
        }
        if says_nothing(line) {
            continue;
        }
        // A line's answers (H10) stay whole: its words are cut instead.
        let line = answers::fit_need(line, NEED_CHARS);
        if clean.iter().any(|seen| seen.eq_ignore_ascii_case(&line)) {
            continue;
        }
        clean.push(line);
        if clean.len() == MAX_NEEDS {
            break;
        }
    }
    clean
}

/// The "Needs you" items of a digest: the lines under its "Needs you"
/// heading, up to the next heading, cleaned as a row keeps them.
pub fn digest_needs(digest: &str) -> Vec<String> {
    let mut inside = false;
    let mut lines: Vec<String> = Vec::new();
    for line in digest.lines() {
        let trimmed = line.trim();
        if let Some(heading) = trimmed.strip_prefix('#') {
            let heading = heading.trim_start_matches('#').trim().to_lowercase();
            inside = heading.starts_with("needs you");
            continue;
        }
        if inside {
            lines.push(trimmed.to_owned());
        }
    }
    clean_needs(&lines)
}

/// A fresh digest, for a new bug's home: what needs the person, and what's
/// new. What the crew is doing now isn't the digest's: the engine keeps it
/// (the guide's "Crew now") and every view shows it from the sessions.
pub fn digest_template(name: &str) -> String {
    format!("# {name}: digest\n\n## Needs you\n\n## New\n")
}

/// How a bug's first message starts: Halterio sends it when the bug is
/// made, so the bug speaks first. A view hides it and says "Setting up"
/// while that turn runs.
pub const KICKOFF_MARK: &str = "[Halterio: the person just made you";

/// The first message a new bug gets: it introduces itself and asks what it
/// is for. Halterio's own words.
pub fn kickoff_prompt(name: &str) -> String {
    format!(
        "{KICKOFF_MARK}, {name}, a lead in the Hive. Nobody typed this.]\n\n\
Say hello in two or three sentences: who you are, that you plan the work, keep the notes and \
run a crew of sessions that do the building, reviewing and research, and that the person \
steers. Then ask two things: what you are for (which project or area of work), and what to \
start on first. Start nothing yet, and don't mention this message."
    )
}

/// Whether `text` is a bug's kickoff ([`kickoff_prompt`]).
pub fn is_kickoff(text: &str) -> bool {
    text.trim_start().starts_with(KICKOFF_MARK)
}

/// How much of the crew rules a brief, or a message the person sends a crew
/// session, carries.
pub const CREW_RULES_MAX: usize = 1500;

/// The lines of a rules file that aren't headings or blank.
fn rule_lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'))
}

/// The rules a bug's crew follow, from its home's `RULES.md` (`rules`, the
/// person's standing rules, which hold for anyone working for the bug) and
/// `CREW.md` (`crew`, the crew's own): the person's first, each rule once, at
/// most [`CREW_RULES_MAX`] characters. `None` when there are none yet.
pub fn crew_rules(rules: &str, crew: &str) -> Option<String> {
    let mut seen: Vec<String> = Vec::new();
    let mut out = String::new();
    for line in rule_lines(rules).chain(rule_lines(crew)) {
        let key = line
            .trim_start_matches(['-', '*', ' '])
            .trim()
            .to_lowercase();
        if key.is_empty() || seen.contains(&key) {
            continue;
        }
        if out.chars().count() + line.chars().count() + 1 > CREW_RULES_MAX {
            out.push_str("(more rules didn't fit: ask your lead)\n");
            break;
        }
        seen.push(key);
        out.push_str(line);
        out.push('\n');
    }
    let out = out.trim_end();
    (!out.is_empty()).then(|| out.to_owned())
}

/// One file in a bug's home, as its host lists it (`HiveFiles`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeFile {
    /// `RULES.md`, `CREW.md`, `NOTES.md`, or `reports/<name>.md`.
    pub name: String,
    pub bytes: u64,
    /// When it was last written, Unix ms.
    #[serde(default)]
    pub modified_ms: i64,
    /// How it starts, for a card.
    #[serde(default)]
    pub preview: String,
    /// On `NOTES.md`: when Halterio last tidied it (H14), while the text
    /// before is kept beside it ([`NOTES_PREV_FILE`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tidied: Option<HomeTidy>,
}

/// A bug's home: where it is on its host, and what is in it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeFiles {
    pub home: String,
    #[serde(default)]
    pub files: Vec<HomeFile>,
}

/// One file of a bug's home, whole.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeFileContent {
    pub name: String,
    pub content: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_settle_refusal_names_the_bug_when_it_has_a_name() {
        assert_eq!(
            settle_refusal(Some("Scout")),
            "Scout is in the Hive, and a bug doesn’t settle. Take it out of the Hive first."
        );
        assert_eq!(
            settle_refusal(Some("  ")),
            "This session is in the Hive, and a bug doesn’t settle. Take it out of the Hive first."
        );
        assert_eq!(settle_refusal(None), settle_refusal(Some("")));
    }

    #[test]
    fn species_names_round_trip_and_an_unknown_one_is_the_default() {
        for species in Species::ALL {
            assert_eq!(Species::parse(species.as_str()), species);
            let json = serde_json::to_value(species).unwrap();
            assert_eq!(json, serde_json::json!(species.as_str()));
            assert_eq!(serde_json::from_value::<Species>(json).unwrap(), species);
        }
        assert_eq!(Species::parse("cicada"), Species::Ant);
        assert_eq!(
            serde_json::from_value::<Species>(serde_json::json!("cicada")).unwrap(),
            Species::Ant
        );
    }

    #[test]
    fn a_bug_reads_without_its_optional_fields() {
        let bug: HiveBug = serde_json::from_value(serde_json::json!({
            "sessionId": "c1",
            "species": "bee",
            "createdAt": "2026-11-18T00:00:00Z",
        }))
        .unwrap();
        assert_eq!(bug.species, Species::Bee);
        assert!(bug.space_ids.is_empty() && bug.github_repos.is_empty());
        assert!(bug.pull_request_news, "pull request news is on by default");
        let json = serde_json::to_string(&bug).unwrap();
        assert!(!json.contains("spaceIds") && !json.contains("githubRepos"));
        assert!(!json.contains("pullRequestNews"));
        assert!(!bug.paused && bug.held == 0, "running, nothing held");
        assert!(!json.contains("paused") && !json.contains("held"));
        assert_eq!(bug.purpose, None);
        assert!(!json.contains("purpose"));
        assert!(!bug.tidy_notes, "tidying is off until the person turns it on");
        assert!(!json.contains("tidyNotes"));
        assert_eq!((bug.hue, &bug.template), (None, &None));
        assert!(!json.contains("hue") && !json.contains("template"));
        let tidying = HiveBug {
            tidy_notes: true,
            ..bug.clone()
        };
        let json = serde_json::to_value(&tidying).unwrap();
        assert_eq!(json["tidyNotes"], true);
        assert_eq!(serde_json::from_value::<HiveBug>(json).unwrap(), tidying);
        let with_purpose = HiveBug {
            purpose: Some("Keep checkout green".into()),
            ..bug.clone()
        };
        let json = serde_json::to_value(&with_purpose).unwrap();
        assert_eq!(json["purpose"], "Keep checkout green");
        assert_eq!(serde_json::from_value::<HiveBug>(json).unwrap(), with_purpose);
        let quiet = HiveBug {
            pull_request_news: false,
            ..bug.clone()
        };
        let json = serde_json::to_value(&quiet).unwrap();
        assert_eq!(json["pullRequestNews"], false);
        assert_eq!(serde_json::from_value::<HiveBug>(json).unwrap(), quiet);
        let paused = HiveBug {
            paused: true,
            held: 3,
            ..bug
        };
        let json = serde_json::to_value(&paused).unwrap();
        assert_eq!(json["paused"], true);
        assert_eq!(json["held"], 3);
        assert_eq!(serde_json::from_value::<HiveBug>(json).unwrap(), paused);
    }

    #[test]
    fn a_face_wears_the_hue_the_person_picked() {
        for dark in [true, false] {
            for species in Species::ALL {
                let own = face_palette(species, dark);
                assert_eq!(face_palette_in(species, None, dark), own);
                let blue = face_palette_in(species, Some(228), dark);
                assert_eq!(blue.body.h, 228.0);
                assert_eq!((blue.body.s, blue.body.l), (own.body.s, own.body.l));
                assert_eq!(blue.glow, own.glow, "a firefly still glows yellow");
                assert!(FACE_HUES.contains(&(face_hue(species) as u16)));
            }
        }
        assert_eq!(clean_hue(0), Some(0));
        assert_eq!(clean_hue(359), Some(359));
        assert_eq!((clean_hue(360), clean_hue(-1)), (None, None));
    }

    #[test]
    fn a_home_file_reads_without_a_tidy_and_keeps_one() {
        let file: HomeFile = serde_json::from_value(serde_json::json!({
            "name": "NOTES.md", "bytes": 10,
        }))
        .unwrap();
        assert_eq!(file.tidied, None);
        assert!(!serde_json::to_string(&file).unwrap().contains("tidied"));
        let tidied = HomeFile {
            tidied: Some(HomeTidy {
                at_ms: 5,
                before: 18_000,
                after: 7_000,
            }),
            ..file
        };
        let json = serde_json::to_value(&tidied).unwrap();
        assert_eq!(json["tidied"]["before"], 18_000);
        assert_eq!(serde_json::from_value::<HomeFile>(json).unwrap(), tidied);
    }

    #[test]
    fn a_paused_bug_s_line_counts_what_waits() {
        assert_eq!(paused_line(0), "Paused");
        assert_eq!(paused_line(1), "Paused · 1 waiting");
        assert_eq!(paused_line(3), "Paused · 3 waiting");
    }

    #[test]
    fn a_kickoff_is_told_from_what_a_person_types() {
        let kickoff = kickoff_prompt("Checkout");
        assert!(is_kickoff(&kickoff));
        assert!(kickoff.contains("Checkout, a lead in the Hive"));
        assert!(!is_kickoff("Ship the checkout"));
        assert!(!is_kickoff("[Message from Halterio chat Alpha]"));
    }

    #[test]
    fn a_digest_s_needs_are_the_lines_under_its_heading() {
        let digest = "# Checkout: digest\n\n## Needs you\n\n- Pick Stripe or Adyen for refunds.\n* 2. Approve the totals PR #412\n- pick stripe or adyen for refunds.\n\n- Nothing\n## New\n- Tax rounding is done.\n\n## In progress\n- Cart drawer UI.\n";
        assert_eq!(
            digest_needs(digest),
            [
                "Pick Stripe or Adyen for refunds.",
                "Approve the totals PR #412"
            ]
        );
        assert!(digest_needs(&digest_template("Checkout")).is_empty());
        assert!(!digest_template("Checkout").contains("In progress"));
        assert!(digest_needs("## Needs you\n- Nothing right now.\n- (none)\n").is_empty());
        assert!(
            digest_needs("- Pick one\n").is_empty(),
            "no heading, no needs"
        );
        assert_eq!(digest_needs("### NEEDS YOU (2)\n1) A\n2) B\n"), ["A", "B"]);

        let many: Vec<String> = (0..20).map(|n| format!("- Item {n}")).collect();
        assert_eq!(clean_needs(&many).len(), MAX_NEEDS);
        let long = clean_needs(&["x".repeat(500)]);
        assert_eq!(long[0].chars().count(), NEED_CHARS);
        assert!(long[0].ends_with('…'));
    }

    #[test]
    fn extra_projects_are_cleaned() {
        let ids = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            clean_space_ids(&ids(&["b", " a ", "b", "", "own"]), Some("own")),
            ids(&["b", "a"])
        );
        let many: Vec<String> = (0..100).map(|n| format!("s{n}")).collect();
        assert_eq!(clean_space_ids(&many, None).len(), MAX_EXTRA_SPACES);
    }

    #[test]
    fn github_repositories_are_cleaned() {
        let ids = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            clean_github_repos(&ids(&[
                "zobeli-dev/halterio",
                " Zobeli-Dev/Halterio ",
                "not a repo",
                "a/b/c",
                "/x",
                "me/site.github.io",
            ])),
            ids(&["zobeli-dev/halterio", "me/site.github.io"])
        );
        let many: Vec<String> = (0..100).map(|n| format!("o/r{n}")).collect();
        assert_eq!(clean_github_repos(&many).len(), MAX_EXTRA_SPACES);
    }
}
