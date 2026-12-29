//! What a bug's briefs carry (docs/design/hive.md §5). A bug is a lead in
//! the Hive; the engine stamps its home on this server ([`HOME_ENV`],
//! `halterio_engine::hive`). Every message the bug sends one of its crew then
//! starts with the rules kept in that home (the person's standing rules in
//! `RULES.md`, then the crew's own in `CREW.md`) and with how to report, so a
//! rule the person gave once reaches each crew session, on any computer,
//! without the lead repeating it.
//!
//! The bug's server also offers [`FILE_TOOL`], which reads and writes the
//! files in that home. The agent's own file tools may not reach the folder
//! (it is outside the session's project, and a sandbox can refuse it); this
//! server isn't sandboxed, and writes nowhere else.
//!
//! When the agent writes its digest (`DIGEST.md`), this server also
//! publishes the digest's "Needs you" lines in the bug's row
//! ([`publish_needs`]), so every device shows them and rings for a new one.
//!
//! A bug may lead from more than one conversation (H13): the engine stamps
//! the bug's id ([`BUG_ENV`]) on every one's server, and one whose own chat
//! isn't the bug is one of its other conversations. There `rules`, `crew`
//! and `notes` only take added lines (another conversation's lines would be
//! lost to a replace), and `digest` is that conversation's own
//! (`threads/<chatId>.md`). Every write holds the home's lock (`.lock`), so
//! two conversations adding a line at once both keep theirs.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};

use super::ToolDef;

pub(super) mod outcome;
pub(super) mod outside;
pub(super) mod playbook;
pub(super) mod purpose;

/// Set by the engine on the MCP server of a chat that is a bug.
const HOME_ENV: &str = "HALTERIO_HIVE_HOME";
/// The bug's id, set beside [`HOME_ENV`] (H13).
const BUG_ENV: &str = "HALTERIO_HIVE_BUG";
/// Held by every write in the home (H13).
const LOCK_FILE: &str = halterio_proto::hive::HOME_LOCK_FILE;
const RULES_FILE: &str = "RULES.md";
const CREW_FILE: &str = "CREW.md";
const DIGEST_FILE: &str = halterio_proto::hive::DIGEST_FILE;

pub(super) const FILE_TOOL: &str = "hive_file";
/// What one write may add, and how large a file may get.
const TEXT_MAX: usize = 16 * 1024;
const FILE_MAX: usize = 128 * 1024;

const FILE_TOOL_DESCRIPTION: &str = "You lead a crew in the Hive, and Halterio keeps a folder of files for you. This reads or writes one. file: `rules` (standing rules from the person, a line each: follow them all), `crew` (rules for your crew, a line each: Halterio puts them in every brief you send, so a rule for the crew goes here once), `notes` (your plan, and each decision with its date and where it came from; Halterio keeps your crew's state in your guide), `report` with `name` (a crew result worth keeping), `digest` (what the person should know at a glance: `## Needs you` and `## New`, a line each; replace it whole whenever what needs the person changes or something finished they should hear about, and take an item out of Needs you once the person has answered it: Halterio shows those lines to the person and tells them about a new one; a Needs you line may end with two or three short answers in brackets, `[Yes | No]`, which the person can tap; mark at most one `(suggested)`, and only when the line says why), `purpose` (what you are for, one sentence, at most 200 characters: Halterio shows it under your name on every device and puts it in your guide from your next turn, so reading it back shows the new one from then; writing it always replaces it), `playbook` with `name` (a procedure your crew follows: put the line `Playbook: <name>` at the top of a brief and Halterio puts its text there; without `name` it lists them; replace with empty text removes one), `journal` (one entry a turn, the newest last: at the end of every turn add one or two sentences on what happened and what is next, for your future sessions; a new session starts from your notes and the newest entries, not from the old conversation; Halterio stamps the time, and adds a plain entry for a turn you didn't record; append only), `journal_old` (entries moved out of the journal as it grew; read only), `notes_prev` (your notes as they were before Halterio last shortened them, when the person turned that on; read only), `guide` (how a lead works, what you are for, and your crew as it is now; read only). Without `text` it returns the file. With `text` it adds that at the end (mode `append`, the default) or replaces the whole file (mode `replace`). Save a rule the moment the person gives it, before you start anything. In one of the bug’s other conversations, `rules`, `crew` and `notes` take added lines only, and `digest` is that conversation’s own.";

pub(super) fn file_def() -> ToolDef {
    ToolDef {
        name: FILE_TOOL,
        description: FILE_TOOL_DESCRIPTION,
        input_schema: json!({
            "type": "object",
            "properties": {
                "file": { "type": "string", "enum": ["rules", "crew", "notes", "notes_prev", "journal", "journal_old", "digest", "report", "purpose", "playbook", "guide"] },
                "name": { "type": "string", "maxLength": 64, "description": "For `report`: the file's name, letters, digits, - and _ (for example the crew session's title or id). For `playbook`: its name, lowercase letters, digits and -." },
                "text": { "type": "string", "maxLength": TEXT_MAX },
                "mode": { "type": "string", "enum": ["append", "replace"], "default": "append" }
            },
            "required": ["file"]
        }),
    }
}

#[derive(Deserialize)]
pub(super) struct FileArgs {
    file: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    mode: Option<String>,
    /// For a `journal` entry in one of the bug's other conversations: its
    /// title, which the server looks up (never from the agent).
    #[serde(skip)]
    pub(super) place: Option<String>,
}

/// The file `args` names, inside `home`. In one of the bug's other
/// conversations (`thread`, H13), the digest is that conversation's own.
fn file_path(home: &Path, args: &FileArgs, thread: Option<&str>) -> Result<PathBuf, String> {
    Ok(match args.file.as_str() {
        "rules" => home.join(RULES_FILE),
        "crew" => home.join(CREW_FILE),
        "notes" => home.join("NOTES.md"),
        "notes_prev" => home.join(halterio_proto::hive::NOTES_PREV_FILE),
        "journal" => home.join(halterio_proto::hive::JOURNAL_FILE),
        "journal_old" => home.join(halterio_proto::hive::JOURNAL_OLD_FILE),
        "digest" => digest_path(home, thread)?,
        "guide" => home.join("LEAD.md"),
        "report" => {
            let name = args.name.as_deref().map(str::trim).unwrap_or_default();
            let name = name.strip_suffix(".md").unwrap_or(name);
            let safe = !name.is_empty()
                && name.len() <= 64
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
            if !safe {
                return Err("A report needs a `name` of letters, digits, - and _.".into());
            }
            home.join("reports").join(format!("{name}.md"))
        }
        other => {
            return Err(format!(
                "There is no `{other}` file: use rules, crew, notes, notes_prev, journal, journal_old, digest, report, purpose, playbook or guide."
            ));
        }
    })
}

/// The digest of the conversation this server speaks for: the home's, or
/// in one of the bug's other conversations its own (H13). Its id names the
/// file, so only a plain one is taken.
fn digest_path(home: &Path, thread: Option<&str>) -> Result<PathBuf, String> {
    match thread {
        Some(thread) if halterio_proto::hive::valid_thread_id(thread) => {
            Ok(home.join(halterio_proto::hive::thread_digest_file(thread)))
        }
        Some(_) => Err("This conversation’s id can’t name its digest.".into()),
        None => Ok(home.join(DIGEST_FILE)),
    }
}

/// Hold `home`'s lock until the guard drops: one write at a time in the
/// home, from any conversation's server (H13). Advisory, as every writer is
/// this tool.
fn lock_home(home: &Path) -> Result<std::fs::File, String> {
    std::fs::create_dir_all(home).map_err(|error| format!("Couldn’t open {}: {error}", home.display()))?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(home.join(LOCK_FILE))
        .map_err(|error| format!("Couldn’t lock {}: {error}", home.display()))?;
    lock.lock()
        .map_err(|error| format!("Couldn’t lock {}: {error}", home.display()))?;
    Ok(lock)
}

/// [`FILE_TOOL`]: read one of the lead's files, or add to it, or replace it.
#[cfg(test)]
pub(super) fn file(home: &Path, args: FileArgs) -> Result<Value, String> {
    file_in(home, args, None)
}

/// [`file`] in one of the bug's other conversations, `thread` (H13): its own
/// digest, and only added lines in the files the conversations share.
pub(super) fn file_in(home: &Path, args: FileArgs, thread: Option<&str>) -> Result<Value, String> {
    if args.file == "playbook" {
        // A playbook's write reads, changes and renames too: under the
        // home's lock, as every write from any conversation is (H13).
        let _lock = if args.text.is_some() {
            Some(lock_home(home)?)
        } else {
            None
        };
        return playbook::file(home, &args);
    }
    let path = file_path(home, &args, thread)?;
    if thread.is_some()
        && args.text.is_some()
        && matches!(args.file.as_str(), "rules" | "crew" | "notes")
        && args.mode.as_deref() == Some("replace")
    {
        return Err("This conversation shares `rules`, `crew` and `notes` with the bug’s other conversations: add a line (mode `append`) instead of replacing the file.".into());
    }
    let failed =
        |what: &str, error: std::io::Error| format!("Couldn’t {what} {}: {error}", path.display());
    // A write reads, changes and renames under the home's lock.
    let _lock = if args.text.is_some() && args.file != "guide" {
        Some(lock_home(home)?)
    } else {
        None
    };
    let current = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(failed("read", error)),
    };
    let Some(text) = args.text.as_deref() else {
        return Ok(json!({ "file": path.to_string_lossy(), "content": current }));
    };
    if args.file == "guide" {
        return Err("The guide is Halterio's: it is rewritten before every turn. Put your own notes in `notes`.".into());
    }
    if args.file == "notes_prev" {
        return Err("`notes_prev` is Halterio’s copy of your notes before a tidy-up: read it, don't write it.".into());
    }
    if args.file == "journal_old" {
        return Err("`journal_old` holds the entries Halterio moved out of your journal: read it, don't write it.".into());
    }
    if args.file == "journal" {
        let place = thread.map(|_| args.place.clone().unwrap_or_else(|| "another conversation".into()));
        return journal_entry(home, &path, text, args.mode.as_deref(), place.as_deref());
    }
    if text.len() > TEXT_MAX {
        return Err(format!(
            "That is more than {TEXT_MAX} bytes: write it in parts."
        ));
    }
    let content = match args.mode.as_deref().unwrap_or("append") {
        "replace" => format!("{}\n", text.trim_end()),
        "append" => {
            let mut content = current;
            if !content.is_empty() && !content.ends_with('\n') {
                content.push('\n');
            }
            content.push_str(text.trim_end());
            content.push('\n');
            content
        }
        other => {
            return Err(format!(
                "There is no mode `{other}`: use append or replace."
            ));
        }
    };
    if content.len() > FILE_MAX {
        return Err(format!(
            "That would make the file larger than {FILE_MAX} bytes. Replace it with a shorter version first."
        ));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| failed("make the folder for", error))?;
    }
    // Whole or not at all: the engine and the views read these files while
    // the agent writes them.
    let partial = path.with_file_name(format!(
        ".{}.partial",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("file")
    ));
    std::fs::write(&partial, &content).map_err(|error| failed("write", error))?;
    std::fs::rename(&partial, &path).map_err(|error| failed("write", error))?;
    Ok(json!({ "file": path.to_string_lossy(), "content": content }))
}

/// A `journal` write: one entry at the end, stamped with the local time,
/// the oldest entries moved to `journal_old` past the journal's size
/// (`halterio_proto::hive::append_journal`). Called under the home's lock.
fn journal_entry(
    home: &Path,
    path: &Path,
    text: &str,
    mode: Option<&str>,
    place: Option<&str>,
) -> Result<Value, String> {
    if mode.is_some_and(|mode| mode != "append") {
        return Err("The journal takes one entry at a time (mode `append`): Halterio keeps its size.".into());
    }
    if text.trim().is_empty() {
        return Err("A journal entry needs some text: what happened this turn and what is next.".into());
    }
    let failed =
        |what: &str, error: std::io::Error| format!("Couldn’t {what} {}: {error}", path.display());
    let read = |path: &Path| match std::fs::symlink_metadata(path) {
        Ok(meta) if !meta.file_type().is_file() => {
            Err(format!("Couldn’t write {}: it isn’t a plain file.", path.display()))
        }
        Ok(_) => std::fs::read_to_string(path).map_err(|error| failed("read", error)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(failed("read", error)),
    };
    let at = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
    let entry = halterio_proto::hive::journal_entry(&at, place, text);
    let out = halterio_proto::hive::append_journal(&read(path)?, &entry);
    let write = |path: &Path, content: &str| {
        let partial = path.with_file_name(format!(
            ".{}.partial",
            path.file_name().and_then(|n| n.to_str()).unwrap_or("file")
        ));
        std::fs::write(&partial, content).map_err(|error| failed("write", error))?;
        std::fs::rename(&partial, path).map_err(|error| failed("write", error))
    };
    if !out.moved.is_empty() {
        let old = home.join(halterio_proto::hive::JOURNAL_OLD_FILE);
        let current = read(&old)?;
        write(&old, &halterio_proto::hive::append_old_journal(&current, &out.moved))?;
    }
    std::fs::create_dir_all(home).map_err(|error| failed("make the folder for", error))?;
    write(path, &out.journal)?;
    Ok(json!({ "file": path.to_string_lossy(), "entry": entry }))
}

impl FileArgs {
    /// This call adds a journal entry.
    pub(super) fn writes_journal(&self) -> bool {
        self.file == "journal" && self.text.is_some()
    }

    /// This call writes the digest.
    pub(super) fn writes_digest(&self) -> bool {
        self.file == "digest" && self.text.is_some()
    }

    /// This call reads or sets what the bug is for (H6), which is the
    /// row's, not a file ([`purpose`]).
    pub(super) fn is_purpose(&self) -> bool {
        self.file == "purpose"
    }
}

/// After the digest was written: publish its "Needs you" lines in the bug's
/// row, through the engine this server belongs to (the bug's host). The file
/// is written either way; `result` says what was published, or that it
/// wasn't (the engine publishes it again before the bug's next turn).
///
/// In one of the bug's other conversations (`thread`, H13) it publishes that
/// conversation's lines; the engine merges them with the others' into the
/// bug's row.
pub(super) async fn publish_needs(
    halterio: &crate::Halterio,
    home: &Path,
    thread: Option<&str>,
    result: &mut Value,
) {
    let Some(chat_id) = halterio.origin().chat_id.clone() else {
        return;
    };
    let Ok(path) = digest_path(home, thread) else {
        return;
    };
    let digest = std::fs::read_to_string(path).unwrap_or_default();
    let needs = halterio_proto::hive::digest_needs(&digest);
    match halterio
        .mutate(json!({ "op": "setHiveNeeds", "chatId": chat_id, "needs": needs }))
        .await
    {
        Ok(_) => result["needsYou"] = json!(needs),
        Err(error) => {
            tracing::warn!(error = %format!("{error:#}"), "couldn't publish the digest");
            result["needsYou"] = json!(needs);
            result["published"] = json!(false);
        }
    }
}

/// The bug this server leads for, as the engine stamped it (H13): its own
/// chat, or for one of the bug's other conversations the bug's.
pub(super) fn bug_from_env() -> Option<String> {
    std::env::var(BUG_ENV)
        .ok()
        .map(|bug| bug.trim().to_owned())
        .filter(|bug| !bug.is_empty())
}

/// The home of the bug this server speaks for, as the engine stamped it.
pub(super) fn home_from_env() -> Option<PathBuf> {
    std::env::var(HOME_ENV)
        .ok()
        .map(|home| home.trim().to_owned())
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
}

/// The rules a brief carries: the person's standing rules (`RULES.md`),
/// which hold for anyone working for the bug, then the crew's own
/// (`CREW.md`), each once (`halterio_proto::hive::crew_rules`). `None` when
/// there are none yet.
///
/// Both files, not the crew's alone: a lead told "never push" may save it
/// only as its own rule (a live run did), and its crew must still hear it.
pub(super) fn crew_rules(home: &Path) -> Option<String> {
    let read = |file: &str| std::fs::read_to_string(home.join(file)).unwrap_or_default();
    halterio_proto::hive::crew_rules(&read(RULES_FILE), &read(CREW_FILE))
}

/// A lead's message to one of its crew: the crew rules, how to report, then
/// what the lead wrote.
pub(super) fn brief(rules: Option<&str>, text: &str) -> String {
    let report = "In your `report_result` summary, say the outcome first, then what you need from the person or from your lead (or that you need nothing), then one thing worth knowing next time.";
    match rules {
        Some(rules) => format!("Rules for this crew:\n{rules}\n\n{report}\n\n{text}"),
        None => format!("{report}\n\n{text}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_brief_carries_the_persons_rules_and_the_crews() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(crew_rules(dir.path()), None, "no files yet");
        std::fs::write(dir.path().join(CREW_FILE), "# Rules for Checkout’s crew\n").unwrap();
        std::fs::write(dir.path().join(RULES_FILE), "# Rules for Checkout\n").unwrap();
        assert_eq!(crew_rules(dir.path()), None, "only headings");

        std::fs::write(
            dir.path().join(CREW_FILE),
            "# Rules for Checkout’s crew\n\n- Never push.\n- Open pull requests as drafts.\n\n## Later\n",
        )
        .unwrap();
        assert_eq!(
            crew_rules(dir.path()).as_deref(),
            Some("- Never push.\n- Open pull requests as drafts.")
        );

        // The person's rules lead, and one in both files is said once.
        std::fs::write(
            dir.path().join(RULES_FILE),
            "# Rules for Checkout\nNever push.\n- Ask before three sessions.\n",
        )
        .unwrap();
        assert_eq!(
            crew_rules(dir.path()).as_deref(),
            Some("Never push.\n- Ask before three sessions.\n- Open pull requests as drafts.")
        );

        // A lead that kept everything as its own rules: its crew still hears.
        std::fs::remove_file(dir.path().join(CREW_FILE)).unwrap();
        assert_eq!(
            crew_rules(dir.path()).as_deref(),
            Some("Never push.\n- Ask before three sessions.")
        );

        let long: String = (0..200)
            .map(|n| format!("- Rule number {n} of many.\n"))
            .collect();
        std::fs::write(dir.path().join(CREW_FILE), long).unwrap();
        let rules = crew_rules(dir.path()).unwrap();
        assert!(rules.chars().count() <= halterio_proto::hive::CREW_RULES_MAX + 60);
        assert!(rules.ends_with("ask your lead)"));
    }

    fn args(value: Value) -> FileArgs {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn a_journal_entry_is_stamped_and_appended_only() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let first = file(
            home,
            args(json!({ "file": "journal", "text": "Opened PR #12 for refunds.\nNext: emails." })),
        )
        .unwrap();
        let entry = first["entry"].as_str().unwrap();
        assert!(entry.starts_with("- 20"), "{entry}");
        assert!(entry.ends_with(" · Opened PR #12 for refunds. Next: emails."), "{entry}");
        file(home, args(json!({ "file": "journal", "text": "Merged." }))).unwrap();
        let read = file(home, args(json!({ "file": "journal" }))).unwrap();
        let content = read["content"].as_str().unwrap();
        assert!(content.starts_with("# Journal\n\n"));
        assert_eq!(content.matches("\n- ").count(), 2, "{content}");
        assert!(content.trim_end().ends_with(" · Merged."));

        let error = file(
            home,
            args(json!({ "file": "journal", "text": "x", "mode": "replace" })),
        )
        .unwrap_err();
        assert!(error.contains("one entry at a time"), "{error}");
        let error = file(home, args(json!({ "file": "journal", "text": "  " }))).unwrap_err();
        assert!(error.contains("needs some text"), "{error}");
        let error = file(home, args(json!({ "file": "journal_old", "text": "x" }))).unwrap_err();
        assert!(error.contains("read it, don't write it"), "{error}");
    }

    #[test]
    fn a_conversations_journal_entry_says_where() {
        let dir = tempfile::tempdir().unwrap();
        let mut named = args(json!({ "file": "journal", "text": "CI green." }));
        named.place = Some("Morning check".into());
        let out = file_in(dir.path(), named, Some("t1")).unwrap();
        assert!(out["entry"].as_str().unwrap().contains(" · in “Morning check” · CI green."));
        let out = file_in(dir.path(), args(json!({ "file": "journal", "text": "x" })), Some("t1")).unwrap();
        assert!(out["entry"].as_str().unwrap().contains(" · in “another conversation” · x"));
    }

    #[test]
    fn the_file_tool_reads_appends_and_replaces_inside_the_home() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        std::fs::write(home.join("RULES.md"), "# Rules for Checkout\n").unwrap();

        let read = file(home, args(json!({ "file": "rules" }))).unwrap();
        assert_eq!(read["content"], "# Rules for Checkout\n");
        let added = file(
            home,
            args(json!({ "file": "rules", "text": "- Never push.\n\n" })),
        )
        .unwrap();
        assert_eq!(added["content"], "# Rules for Checkout\n- Never push.\n");
        file(
            home,
            args(json!({ "file": "rules", "text": "- Ask before three." })),
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(home.join("RULES.md")).unwrap(),
            "# Rules for Checkout\n- Never push.\n- Ask before three.\n"
        );
        file(
            home,
            args(json!({ "file": "crew", "text": "# Crew\n- Drafts only.", "mode": "replace" })),
        )
        .unwrap();
        assert_eq!(
            crew_rules(home).as_deref(),
            Some("- Never push.\n- Ask before three.\n- Drafts only.")
        );

        // A report is a file of its own; its name can't leave the folder.
        let report = file(
            home,
            args(json!({ "file": "report", "name": "worktrees.md", "text": "Done." })),
        )
        .unwrap();
        assert!(
            report["file"]
                .as_str()
                .unwrap()
                .ends_with("reports/worktrees.md")
        );
        for name in ["../x", "a/b", "", "a b"] {
            assert!(
                file(
                    home,
                    args(json!({ "file": "report", "name": name, "text": "x" }))
                )
                .is_err(),
                "{name:?}"
            );
        }
        assert!(file(home, args(json!({ "file": "report", "text": "x" }))).is_err());

        // The digest is a file like the others, replaced whole.
        let digest = file(
            home,
            args(json!({ "file": "digest", "mode": "replace",
                "text": "# Digest\n## Needs you\n- Pick a provider\n## New\n## In progress\n" })),
        )
        .unwrap();
        assert!(digest["file"].as_str().unwrap().ends_with("DIGEST.md"));
        assert_eq!(
            halterio_proto::hive::digest_needs(
                &std::fs::read_to_string(home.join("DIGEST.md")).unwrap()
            ),
            ["Pick a provider"]
        );
        assert!(args(json!({ "file": "digest", "text": "x" })).writes_digest());
        assert!(!args(json!({ "file": "digest" })).writes_digest());
        assert!(!args(json!({ "file": "notes", "text": "x" })).writes_digest());
        assert!(
            std::fs::read_dir(home).unwrap().all(|entry| !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".partial")),
            "no partial file is left behind"
        );

        // The guide is read only, and nothing else is a file.
        std::fs::write(home.join("LEAD.md"), "# How Checkout leads\n").unwrap();
        assert_eq!(
            file(home, args(json!({ "file": "guide" }))).unwrap()["content"],
            "# How Checkout leads\n"
        );
        assert!(file(home, args(json!({ "file": "guide", "text": "x" }))).is_err());
        assert!(file(home, args(json!({ "file": "secrets" }))).is_err());
        assert!(
            file(
                home,
                args(json!({ "file": "notes", "text": "x", "mode": "prepend" }))
            )
            .is_err()
        );
        assert!(
            file(
                home,
                args(json!({ "file": "notes", "text": "x".repeat(TEXT_MAX + 1) }))
            )
            .is_err()
        );
    }

    /// H12: the crew's state is the engine's (the guide's "Crew now"), so the
    /// tool no longer asks for crew lines in the notes or "In progress".
    #[test]
    fn the_file_tool_leaves_the_crew_to_halterio() {
        let description = file_def().description;
        assert!(!description.contains("In progress"));
        assert!(!description.contains("a line for each crew session"));
        assert!(description.contains("`## Needs you` and `## New`"));
        assert!(description.contains("Halterio keeps your crew's state in your guide"));
    }

    #[test]
    fn a_brief_leads_with_the_rules_and_ends_with_the_task() {
        let with = brief(Some("- Never push."), "Fix the flaky test.");
        assert!(
            with.starts_with(
                "Rules for this crew:\n- Never push.\n\nIn your `report_result` summary"
            )
        );
        assert!(with.ends_with("\n\nFix the flaky test."));
        let without = brief(None, "Fix the flaky test.");
        assert!(without.starts_with("In your `report_result` summary"));
        assert!(without.ends_with("\n\nFix the flaky test."));
    }

    /// H13: in one of the bug's other conversations, the shared files take
    /// added lines only, and the digest is that conversation's own.
    #[test]
    fn another_conversation_adds_lines_and_keeps_its_own_digest() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        std::fs::write(home.join("RULES.md"), "# Rules for Checkout\n").unwrap();
        std::fs::write(home.join("DIGEST.md"), "## Needs you\n- The home's\n").unwrap();
        for file in ["rules", "crew", "notes"] {
            let error = file_in(
                home,
                args(json!({ "file": file, "text": "x", "mode": "replace" })),
                Some("t1"),
            )
            .unwrap_err();
            assert!(error.contains("add a line (mode `append`)"), "{error}");
        }
        file_in(home, args(json!({ "file": "rules", "text": "- Never push." })), Some("t1")).unwrap();
        assert_eq!(
            std::fs::read_to_string(home.join("RULES.md")).unwrap(),
            "# Rules for Checkout\n- Never push.\n"
        );
        // The bug's own session may still replace them.
        file_in(
            home,
            args(json!({ "file": "notes", "text": "# Notes", "mode": "replace" })),
            None,
        )
        .unwrap();

        let digest = file_in(
            home,
            args(json!({ "file": "digest", "mode": "replace", "text": "## Needs you\n- Approve #412" })),
            Some("t1"),
        )
        .unwrap();
        assert!(digest["file"].as_str().unwrap().ends_with("threads/t1.md"), "{digest}");
        assert_eq!(
            std::fs::read_to_string(home.join("DIGEST.md")).unwrap(),
            "## Needs you\n- The home's\n",
            "the home's digest is left alone"
        );
        let read = file_in(home, args(json!({ "file": "digest" })), Some("t1")).unwrap();
        assert_eq!(read["content"], "## Needs you\n- Approve #412\n");
        assert!(file_def().description.contains("`digest` is that conversation’s own"));
    }

    /// H13: two conversations' servers adding lines at the same moment keep
    /// every line (each write holds the home's lock).
    #[test]
    fn two_conversations_appending_at_once_keep_every_line() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_owned();
        std::fs::write(home.join("NOTES.md"), "# Notes\n").unwrap();
        let writers: Vec<_> = ["bug", "t1"]
            .into_iter()
            .map(|who| {
                let home = home.clone();
                std::thread::spawn(move || {
                    for n in 0..50 {
                        let thread = (who != "bug").then_some(who);
                        file_in(
                            &home,
                            args(json!({ "file": "notes", "text": format!("- {who} {n}") })),
                            thread,
                        )
                        .unwrap();
                    }
                })
            })
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }
        let notes = std::fs::read_to_string(home.join("NOTES.md")).unwrap();
        let lines: Vec<&str> = notes.lines().filter(|line| line.starts_with("- ")).collect();
        assert_eq!(lines.len(), 100, "{notes}");
        for who in ["bug", "t1"] {
            for n in 0..50 {
                assert!(lines.contains(&format!("- {who} {n}").as_str()), "{who} {n}");
            }
        }
    }

    /// Review of #364: a playbook's write holds the home's lock too.
    #[test]
    fn two_conversations_adding_to_a_playbook_at_once_keep_every_step() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_owned();
        file_in(
            &home,
            args(json!({ "file": "playbook", "name": "release", "text": "- start" })),
            None,
        )
        .unwrap();
        let writers: Vec<_> = ["bug", "t1"]
            .into_iter()
            .map(|who| {
                let home = home.clone();
                std::thread::spawn(move || {
                    for n in 0..30 {
                        let thread = (who != "bug").then_some(who);
                        file_in(
                            &home,
                            args(json!({
                                "file": "playbook", "name": "release",
                                "text": format!("- {who} {n}"),
                            })),
                            thread,
                        )
                        .unwrap();
                    }
                })
            })
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }
        let read = file_in(
            &home,
            args(json!({ "file": "playbook", "name": "release" })),
            None,
        )
        .unwrap();
        let content = read["content"].as_str().unwrap();
        for who in ["bug", "t1"] {
            for n in 0..30 {
                assert!(
                    content.lines().any(|line| line == format!("- {who} {n}")),
                    "{who} {n}: {content}"
                );
            }
        }
    }

    /// A conversation's id names its digest: one that isn't a plain file
    /// name is refused, never followed out of the home.
    #[test]
    fn a_conversation_id_that_isn_t_a_file_name_writes_no_digest() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("hive").join("bug");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("RULES.md"), "# Rules\n").unwrap();
        let error = file_in(
            &home,
            args(json!({ "file": "digest", "text": "## Needs you\n", "mode": "replace" })),
            Some("../bug/RULES"),
        )
        .unwrap_err();
        assert!(error.contains("can’t name its digest"), "{error}");
        assert_eq!(std::fs::read_to_string(home.join("RULES.md")).unwrap(), "# Rules\n");
    }

    /// H14: the notes before a tidy-up can be read, never written.
    #[test]
    fn the_notes_before_a_tidy_up_are_read_only() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let read = file(home, args(json!({ "file": "notes_prev" }))).unwrap();
        assert_eq!(read["content"], "", "none kept yet");
        std::fs::write(home.join("NOTES.prev.md"), "# Notes\n- old\n").unwrap();
        let read = file(home, args(json!({ "file": "notes_prev" }))).unwrap();
        assert_eq!(read["content"], "# Notes\n- old\n");
        assert!(read["file"].as_str().unwrap().ends_with("NOTES.prev.md"));
        let refused = file(home, args(json!({ "file": "notes_prev", "text": "x" }))).unwrap_err();
        assert!(refused.contains("read it, don't write it"), "{refused}");
        assert_eq!(
            std::fs::read_to_string(home.join("NOTES.prev.md")).unwrap(),
            "# Notes\n- old\n"
        );
        assert!(file_def().description.contains("`notes_prev`"));
        assert!(file_def().input_schema.to_string().contains("notes_prev"));
    }

    /// H10: the lead learns it can offer answers the person taps.
    #[test]
    fn the_file_tool_says_a_needs_you_line_can_offer_answers() {
        let description = file_def().description;
        assert!(description.contains("two or three short answers in brackets, `[Yes | No]`"));
        let example = "Ship it? [Yes | No]";
        assert_eq!(halterio_proto::hive::need_line(example).choices, ["Yes", "No"]);
    }
}
