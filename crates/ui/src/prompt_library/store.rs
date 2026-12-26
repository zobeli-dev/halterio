//! The prompt library's data: what goes in, the file it lives in, the cap,
//! and search. Plain `std` and serde, no GPUI.
//!
//! The file is `{data_dir}/prompt-library.jsonl`, readable by the user only.
//! Each line is one step: a prompt sent, a star set or cleared, a prompt
//! removed, or a clear. A send appends one line without reading the file,
//! so sending costs the same whether or not the library was ever opened.
//! Reading replays the lines, keeps the newest [`CAP`] prompts (starred ones
//! are never dropped), and rewrites the file with one line per prompt when
//! the steps have piled up.
//!
//! A prompt's id is a hash of its text, so sending the same words again
//! moves the earlier entry to the top instead of adding a copy, and keeps
//! its star.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const FILE_NAME: &str = "prompt-library.jsonl";

/// How many prompts the library keeps. Past it the oldest unstarred go.
pub const CAP: usize = 5_000;

/// The longest prompt kept, in characters. A larger one (a pasted log, a
/// spec) is left out: the library is for prompts you'd type again.
pub const MAX_CHARS: usize = 4_000;

/// Lines beyond one per prompt that a read tolerates before rewriting the
/// file.
const COMPACT_SLACK: usize = 500;

pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE_NAME)
}

/// Who sent a message. Only [`Sender::Composer`] goes into the library: the
/// others never pass through this device's composer, and are listed so the
/// rule is written down (and tested) in one place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sender {
    /// Typed (or pasted) by the user in this device's composer and sent.
    Composer,
    /// An agent: a side chat's brief, a `create_chat` from the Halterio MCP
    /// server.
    Agent,
    /// An automation's run.
    Automation,
    /// A goal continuation (IM3).
    GoalContinuation,
    /// An auto-fix request for a failing check (IM4).
    AutoFix,
    /// Halterio's own follow-up, such as a turn retried after a failure.
    Halterio,
    /// Another device: a phone, the web app, another computer.
    OtherDevice,
}

/// The text that goes into the library for a message, or `None` when it
/// stays out: not sent by hand here, empty, or longer than [`MAX_CHARS`].
/// Paste cards must already be expanded: a card counts as its text.
pub fn admit(sender: Sender, text: &str) -> Option<&str> {
    if sender != Sender::Composer {
        return None;
    }
    let text = text.trim();
    if text.is_empty() || text.chars().count() > MAX_CHARS {
        return None;
    }
    Some(text)
}

/// FNV-1a over the text: stable across builds and platforms, which a
/// `std` hasher isn't.
pub fn prompt_id(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// One prompt in the library.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Prompt {
    pub id: String,
    pub text: String,
    /// When it was last sent, epoch milliseconds.
    pub sent_at: i64,
    /// The session it was last sent to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
    /// The session's title then, for a session that is gone now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    /// Files that went with it.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub attachments: u32,
    /// Where to read those files back from: a reference to each upload, not
    /// its bytes ([`SavedFile`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<SavedFile>,
    /// The devices that hold the uploads, in the order to ask them: this
    /// device first when it kept a copy.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<String>,
    /// The message as the session stored it, for a prompt recorded before
    /// [`Self::files`] existed: its uploads are found through it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    /// The texts of the paste and selection cards in [`Self::text`], by card
    /// id: the composer's card store lasts one run of the app, so Insert
    /// puts them back in it.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub pastes: std::collections::BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub starred: bool,
}

/// One upload that went out with a prompt.
///
/// `upload` is `pending://{uploadId}/{name}`: every send, queued or not,
/// commits an upload to `{uploads}/{id8}-{name}` on the devices that hold
/// it, and an engine resolves the ref against its own uploads folder. So
/// the library keeps a reference, never the bytes, and the reference
/// outlives the session: deleting a session leaves its uploads in place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedFile {
    pub upload: String,
    /// The chip (`Image 1`) that named it in the text, if one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chip: Option<u32>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl Prompt {
    /// A prompt as sent now. `text` should come through [`admit`].
    pub fn sent(text: &str, sent_at: i64) -> Self {
        Self {
            id: prompt_id(text),
            text: text.to_owned(),
            sent_at,
            chat_id: None,
            session_title: None,
            project_id: None,
            project_name: None,
            attachments: 0,
            files: Vec::new(),
            hosts: Vec::new(),
            message_id: None,
            pastes: Default::default(),
            starred: false,
        }
    }
}

/// One line of the file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum Step {
    /// Sent (again): goes to the top, keeping a star it had.
    Add(Prompt),
    Star {
        id: String,
        on: bool,
    },
    Remove {
        id: String,
    },
    /// "Clear prompt history": every unstarred prompt goes.
    Clear,
}

/// The library in memory: newest first, starred or not.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Library {
    prompts: Vec<Prompt>,
}

impl Library {
    pub fn from_prompts(mut prompts: Vec<Prompt>) -> Self {
        prompts.sort_by_key(|p| std::cmp::Reverse(p.sent_at));
        Self { prompts }
    }

    /// Newest first.
    pub fn prompts(&self) -> &[Prompt] {
        &self.prompts
    }

    pub fn get(&self, id: &str) -> Option<&Prompt> {
        self.prompts.iter().find(|p| p.id == id)
    }

    pub fn len(&self) -> usize {
        self.prompts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.prompts.is_empty()
    }

    pub fn apply(&mut self, step: Step) {
        match step {
            Step::Add(mut prompt) => {
                if let Some(at) = self.prompts.iter().position(|p| p.id == prompt.id) {
                    let earlier = self.prompts.remove(at);
                    prompt.starred |= earlier.starred;
                }
                let at = self
                    .prompts
                    .partition_point(|other| other.sent_at > prompt.sent_at);
                self.prompts.insert(at, prompt);
            }
            Step::Star { id, on } => {
                if let Some(prompt) = self.prompts.iter_mut().find(|p| p.id == id) {
                    prompt.starred = on;
                }
            }
            Step::Remove { id } => self.prompts.retain(|p| p.id != id),
            Step::Clear => self.prompts.retain(|p| p.starred),
        }
    }

    /// Keep at most `cap` prompts: the oldest unstarred go first, and
    /// starred ones stay even past it. Returns how many went.
    pub fn enforce_cap(&mut self, cap: usize) -> usize {
        let mut over = self.prompts.len().saturating_sub(cap);
        if over == 0 {
            return 0;
        }
        let mut dropped = 0;
        for ix in (0..self.prompts.len()).rev() {
            if over == 0 {
                break;
            }
            if !self.prompts[ix].starred {
                self.prompts.remove(ix);
                over -= 1;
                dropped += 1;
            }
        }
        dropped
    }

    /// The file's lines replayed. Lines a newer build wrote that this one
    /// can't read are skipped. Returns the library and how many lines there
    /// were.
    pub fn replay(text: &str) -> (Self, usize) {
        let mut library = Self::default();
        let mut lines = 0;
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            lines += 1;
            match serde_json::from_str::<Step>(line) {
                Ok(step) => library.apply(step),
                Err(error) => tracing::debug!(%error, "skipped a prompt library line"),
            }
        }
        (library, lines)
    }

    /// One line per prompt, oldest first, so a replay rebuilds the same list.
    pub fn to_lines(&self) -> String {
        let mut out = String::new();
        for prompt in self.prompts.iter().rev() {
            if let Ok(line) = serde_json::to_string(&Step::Add(prompt.clone())) {
                out.push_str(&line);
                out.push('\n');
            }
        }
        out
    }
}

/// Create (or open) `path` for appending, readable by the user only.
fn open_private(path: &Path, append: bool) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.create(true);
    if append {
        options.append(true);
    } else {
        options.write(true).truncate(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)
}

/// Add one step to the file.
pub fn append(path: &Path, step: &Step) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut line = serde_json::to_string(step).map_err(io::Error::other)?;
    line.push('\n');
    let mut file = open_private(path, true)?;
    file.write_all(line.as_bytes())
}

/// Replace the file with `library`, atomically.
pub fn rewrite(path: &Path, library: &Library) -> io::Result<()> {
    let tmp = path.with_extension("jsonl.tmp");
    {
        let mut file = open_private(&tmp, false)?;
        file.write_all(library.to_lines().as_bytes())?;
        file.sync_all()?;
    }
    fs::rename(&tmp, path)
}

/// Read the library, capped, and rewrite the file if it had grown well past
/// one line per prompt. A missing file is an empty library.
pub fn load(path: &Path, cap: usize) -> io::Result<Library> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Library::default()),
        Err(error) => return Err(error),
    };
    let (mut library, lines) = Library::replay(&text);
    let dropped = library.enforce_cap(cap);
    if dropped > 0 || lines > library.len() + COMPACT_SLACK {
        if let Err(error) = rewrite(path, &library) {
            tracing::warn!(%error, "couldn’t compact the prompt library");
        }
    }
    Ok(library)
}

/// Every prompt's text as the list shows it (`visible`: chips as their
/// labels, never their link markup), in lowercase and library order, for
/// [`search`]: a search runs on every keystroke, and searching a lowercase
/// copy is several times faster than folding case as it compares.
pub fn fold<'a>(
    library: &'a Library,
    visible: impl Fn(&'a str) -> std::borrow::Cow<'a, str>,
) -> Vec<String> {
    library
        .prompts()
        .iter()
        .map(|prompt| visible(&prompt.text).to_lowercase())
        .collect()
}

/// Whether `haystack` contains `word` (already lowercase), ignoring case.
/// An ASCII word is compared in place, with no copy of the haystack: a
/// search runs over every prompt on each keystroke.
fn contains_folded(haystack: &str, word: &str) -> bool {
    if word.is_empty() {
        return true;
    }
    if word.is_ascii() {
        // Scan for the first letter in either case, then compare the rest.
        let (needle, hay) = (word.as_bytes(), haystack.as_bytes());
        if hay.len() < needle.len() {
            return false;
        }
        let (lower, upper) = (needle[0], needle[0].to_ascii_uppercase());
        let rest = &needle[1..];
        let last = hay.len() - needle.len();
        return (0..=last).any(|at| {
            let byte = hay[at];
            (byte == lower || byte == upper)
                && hay[at + 1..at + needle.len()].eq_ignore_ascii_case(rest)
        });
    }
    haystack.to_lowercase().contains(word)
}

/// What the list shows: a search and the project switch.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Filter {
    pub query: String,
    /// Only prompts sent in this project.
    pub project: Option<String>,
}

/// The prompts to list, as indices into `library.prompts()`: starred first,
/// then the rest, each newest first.
///
/// - `alive` says whether a session still exists. An unstarred prompt whose
///   session is gone is left out; a starred one stays.
/// - `labels` gives the session title and project name shown for a prompt,
///   which the query matches as well as the prompt's text.
/// - `folded` is [`fold`] of the library, kept by the caller between
///   keystrokes; a shorter one (stale) falls back to folding as it goes.
/// - `within`: the result of a search this one narrows (the same library
///   and project, a query this one extends), so a keystroke that adds to
///   the query looks only at what matched before.
///
/// Every word of the query must appear (any order, any case).
pub fn search(
    library: &Library,
    folded: &[String],
    filter: &Filter,
    within: Option<&[usize]>,
    alive: impl Fn(&str) -> bool,
    labels: impl Fn(&Prompt) -> String,
) -> Vec<usize> {
    let words: Vec<String> = filter
        .query
        .split_whitespace()
        .map(str::to_lowercase)
        .collect();
    let mut starred = Vec::new();
    let mut rest = Vec::new();
    let all: Vec<usize>;
    let candidates = match within {
        Some(within) => within,
        None => {
            all = (0..library.len()).collect();
            &all
        }
    };
    for &ix in candidates {
        let Some(prompt) = library.prompts().get(ix) else {
            continue;
        };
        if !prompt.starred && prompt.chat_id.as_deref().is_some_and(|id| !alive(id)) {
            continue;
        }
        if let Some(project) = &filter.project
            && prompt.project_id.as_ref() != Some(project)
        {
            continue;
        }
        if !words.is_empty() {
            let mut label = None;
            let matched = words.iter().all(|word| {
                folded.get(ix).map_or_else(
                    || contains_folded(&prompt.text, word),
                    |text| text.contains(word.as_str()),
                ) || contains_folded(label.get_or_insert_with(|| labels(prompt)), word)
            });
            if !matched {
                continue;
            }
        }
        if prompt.starred {
            starred.push(ix);
        } else {
            rest.push(ix);
        }
    }
    starred.extend(rest);
    starred
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(text: &str, at: i64, chat: &str, project: &str) -> Prompt {
        let mut prompt = Prompt::sent(text, at);
        prompt.chat_id = Some(chat.into());
        prompt.project_id = Some(project.into());
        prompt
    }

    fn texts(library: &Library, ixs: &[usize]) -> Vec<String> {
        ixs.iter()
            .map(|ix| library.prompts()[*ix].text.clone())
            .collect()
    }

    #[test]
    fn only_prompts_sent_by_hand_from_this_composer_go_in() {
        assert_eq!(
            admit(Sender::Composer, "  fix the flaky test \n"),
            Some("fix the flaky test")
        );
        for sender in [
            Sender::Agent,
            Sender::Automation,
            Sender::GoalContinuation,
            Sender::AutoFix,
            Sender::Halterio,
            Sender::OtherDevice,
        ] {
            assert_eq!(admit(sender, "fix the flaky test"), None, "{sender:?}");
        }
        assert_eq!(admit(Sender::Composer, "  \n\t "), None, "empty");
    }

    #[test]
    fn a_prompt_over_the_size_limit_stays_out() {
        let at_limit = "é".repeat(MAX_CHARS);
        assert_eq!(admit(Sender::Composer, &at_limit), Some(at_limit.as_str()));
        let over = "a".repeat(MAX_CHARS + 1);
        assert_eq!(admit(Sender::Composer, &over), None);
        // Characters, not bytes: 4,000 two-byte characters still fit.
        assert!(at_limit.len() > MAX_CHARS);
    }

    #[test]
    fn sending_the_same_words_again_moves_them_up_and_keeps_the_star() {
        let mut library = Library::default();
        library.apply(Step::Add(sent("review the diff", 1, "a", "p")));
        library.apply(Step::Add(sent("write the changelog", 2, "a", "p")));
        library.apply(Step::Star {
            id: prompt_id("review the diff"),
            on: true,
        });
        library.apply(Step::Add(sent("review the diff", 3, "b", "p")));
        assert_eq!(library.len(), 2);
        let top = &library.prompts()[0];
        assert_eq!(
            (top.text.as_str(), top.chat_id.as_deref(), top.starred),
            ("review the diff", Some("b"), true)
        );
    }

    #[test]
    fn the_cap_drops_the_oldest_unstarred_and_keeps_favorites() {
        let mut library = Library::default();
        for n in 0..8 {
            library.apply(Step::Add(sent(&format!("prompt {n}"), n, "a", "p")));
        }
        // The two oldest are starred.
        for n in [0, 1] {
            library.apply(Step::Star {
                id: prompt_id(&format!("prompt {n}")),
                on: true,
            });
        }
        assert_eq!(library.enforce_cap(5), 3);
        let left: Vec<&str> = library.prompts().iter().map(|p| p.text.as_str()).collect();
        assert_eq!(
            left,
            ["prompt 7", "prompt 6", "prompt 5", "prompt 1", "prompt 0"]
        );
        // Favorites alone past the cap all stay.
        assert_eq!(library.enforce_cap(1), 3);
        assert_eq!(library.len(), 2);
        assert!(library.prompts().iter().all(|p| p.starred));
    }

    #[test]
    fn search_matches_words_in_any_order_and_lists_favorites_first() {
        let mut library = Library::default();
        library.apply(Step::Add(sent("Fix the failing login test", 1, "a", "p")));
        library.apply(Step::Add(sent("Review the login page copy", 2, "a", "p")));
        library.apply(Step::Add(sent("Bump the version", 3, "a", "p")));
        library.apply(Step::Star {
            id: prompt_id("Fix the failing login test"),
            on: true,
        });
        let alive = |_: &str| true;
        let none = |_: &Prompt| String::new();
        let all = search(
            &library,
            &fold(&library, std::borrow::Cow::Borrowed),
            &Filter::default(),
            None,
            alive,
            none,
        );
        let filter = Filter {
            query: "LOGIN".into(),
            project: None,
        };
        let wider = Filter {
            query: "LOG".into(),
            project: None,
        };
        let before = search(
            &library,
            &fold(&library, std::borrow::Cow::Borrowed),
            &wider,
            None,
            alive,
            none,
        );
        assert_eq!(
            search(
                &library,
                &fold(&library, std::borrow::Cow::Borrowed),
                &filter,
                Some(&before),
                alive,
                none
            ),
            search(
                &library,
                &fold(&library, std::borrow::Cow::Borrowed),
                &filter,
                None,
                alive,
                none
            ),
            "narrowing the last result gives the same answer"
        );
        assert_eq!(
            search(&library, &[], &filter, None, alive, none),
            search(
                &library,
                &fold(&library, std::borrow::Cow::Borrowed),
                &filter,
                None,
                alive,
                none
            ),
            "without a folded copy, the same answer"
        );
        assert_eq!(
            texts(&library, &all),
            [
                "Fix the failing login test",
                "Bump the version",
                "Review the login page copy"
            ]
        );
        let filter = Filter {
            query: "TEST login".into(),
            project: None,
        };
        assert_eq!(
            texts(
                &library,
                &search(
                    &library,
                    &fold(&library, std::borrow::Cow::Borrowed),
                    &filter,
                    None,
                    alive,
                    none
                )
            ),
            ["Fix the failing login test"]
        );
        // The session title and project name match too.
        let filter = Filter {
            query: "release".into(),
            project: None,
        };
        let labels = |p: &Prompt| {
            if p.text.starts_with("Bump") {
                "Cut the release · halterio".to_string()
            } else {
                String::new()
            }
        };
        assert_eq!(
            texts(
                &library,
                &search(
                    &library,
                    &fold(&library, std::borrow::Cow::Borrowed),
                    &filter,
                    None,
                    alive,
                    labels
                )
            ),
            ["Bump the version"]
        );
    }

    #[test]
    fn words_match_in_any_case_without_copying() {
        assert!(contains_folded("Fix the Login test", "login"));
        assert!(contains_folded("Fix the Login test", "f"));
        assert!(contains_folded("LOGIN", "login"));
        assert!(!contains_folded("log", "login"));
        assert!(!contains_folded("", "a"));
        assert!(contains_folded("anything", ""));
        assert!(contains_folded("Ändere die Übersetzung", "übersetzung"));
        assert!(!contains_folded("logn in", "login"));
    }

    #[test]
    fn the_project_switch_lists_only_that_project() {
        let mut library = Library::default();
        library.apply(Step::Add(sent("in halterio", 1, "a", "halterio")));
        library.apply(Step::Add(sent("in the site", 2, "b", "site")));
        let filter = Filter {
            query: String::new(),
            project: Some("site".into()),
        };
        let found = search(
            &library,
            &fold(&library, std::borrow::Cow::Borrowed),
            &filter,
            None,
            |_| true,
            |_| String::new(),
        );
        assert_eq!(texts(&library, &found), ["in the site"]);
    }

    #[test]
    fn a_deleted_sessions_favorite_survives_and_the_rest_go() {
        let mut library = Library::default();
        library.apply(Step::Add(sent("kept", 1, "gone", "p")));
        library.apply(Step::Add(sent("not kept", 2, "gone", "p")));
        library.apply(Step::Add(sent("still here", 3, "alive", "p")));
        library.apply(Step::Star {
            id: prompt_id("kept"),
            on: true,
        });
        let found = search(
            &library,
            &fold(&library, std::borrow::Cow::Borrowed),
            &Filter::default(),
            None,
            |chat| chat == "alive",
            |_| String::new(),
        );
        assert_eq!(texts(&library, &found), ["kept", "still here"]);
    }

    #[test]
    fn clear_keeps_favorites_and_remove_takes_one() {
        let mut library = Library::default();
        library.apply(Step::Add(sent("a", 1, "c", "p")));
        library.apply(Step::Add(sent("b", 2, "c", "p")));
        library.apply(Step::Add(sent("c", 3, "c", "p")));
        library.apply(Step::Star {
            id: prompt_id("a"),
            on: true,
        });
        library.apply(Step::Remove { id: prompt_id("c") });
        assert_eq!(library.len(), 2);
        library.apply(Step::Clear);
        let left: Vec<&str> = library.prompts().iter().map(|p| p.text.as_str()).collect();
        assert_eq!(left, ["a"]);
    }

    #[test]
    fn the_file_replays_compacts_and_is_private() {
        let dir = tempfile::tempdir().unwrap();
        let file = path(dir.path());
        assert!(load(&file, CAP).unwrap().is_empty(), "no file yet");
        for n in 0..10 {
            append(&file, &Step::Add(sent(&format!("p{n}"), n, "c", "x"))).unwrap();
        }
        append(
            &file,
            &Step::Star {
                id: prompt_id("p2"),
                on: true,
            },
        )
        .unwrap();
        append(&file, &Step::Clear).unwrap();
        append(&file, &Step::Add(sent("p9", 20, "c", "x"))).unwrap();
        // A line from a newer build is skipped, not fatal.
        fs::OpenOptions::new()
            .append(true)
            .open(&file)
            .unwrap()
            .write_all(b"{\"op\":\"rename\",\"id\":\"x\"}\n")
            .unwrap();
        let library = load(&file, CAP).unwrap();
        let left: Vec<&str> = library.prompts().iter().map(|p| p.text.as_str()).collect();
        assert_eq!(left, ["p9", "p2"]);

        // Over the cap, the read rewrites the file to what it kept.
        let library = load(&file, 1).unwrap();
        assert_eq!(library.len(), 1);
        assert_eq!(library.prompts()[0].text, "p2", "the favorite stays");
        let text = fs::read_to_string(&file).unwrap();
        assert_eq!(text.lines().count(), 1);
        assert_eq!(Library::replay(&text).0, library);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn uploads_are_kept_as_references_and_a_resend_replaces_them() {
        let mut first = sent("look at this", 1, "c", "p");
        first.attachments = 1;
        first.hosts = vec!["me".into()];
        first.files = vec![SavedFile {
            upload: "pending://a1/Image 1.png".into(),
            chip: Some(1),
        }];
        let mut library = Library::default();
        library.apply(Step::Add(first.clone()));
        library.apply(Step::Star {
            id: first.id.clone(),
            on: true,
        });
        let (replayed, _) = Library::replay(&library.to_lines());
        assert_eq!(replayed.prompts()[0].files, first.files);
        assert_eq!(replayed.prompts()[0].hosts, ["me"]);
        // Sent again without them: the newer send's (no) uploads, the star kept.
        library.apply(Step::Add(sent("look at this", 2, "c", "p")));
        let again = &library.prompts()[0];
        assert!(again.files.is_empty() && again.starred);
    }

    #[test]
    fn search_matches_what_the_list_shows_not_the_markup() {
        let mut library = Library::default();
        library.apply(Step::Add(sent(
            "[Image 1](halterio-image:1) What is this?",
            1,
            "c",
            "p",
        )));
        // As the panel folds it: chips as their labels.
        let visible = |raw: &str| {
            std::borrow::Cow::Owned(raw.replace("[Image 1](halterio-image:1)", "Image 1"))
        };
        let folded = fold(&library, visible);
        let find = |query: &str| {
            let filter = Filter {
                query: query.into(),
                project: None,
            };
            search(
                &library,
                &folded,
                &filter,
                None,
                |_| true,
                |_| String::new(),
            )
            .len()
        };
        assert_eq!(find("image 1 what"), 1);
        assert_eq!(find("halterio-image"), 0);
    }

    #[test]
    fn an_unknown_field_or_missing_optional_reads_fine() {
        let line = r#"{"op":"add","id":"1","text":"hi","sentAt":5,"future":true}"#;
        let (library, lines) = Library::replay(line);
        assert_eq!(lines, 1);
        assert_eq!(library.prompts()[0].attachments, 0);
        assert!(!library.prompts()[0].starred);
    }
}
