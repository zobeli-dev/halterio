//! `hive_file` with file `playbook` (H17): a bug's own playbooks, and the
//! brief that names one.
//!
//! A playbook is `playbooks/<name>/SKILL.md` in the bug's home, a skill file
//! (`halterio_proto::hive::playbook_file` writes its front matter). It isn't
//! installed anywhere: when a lead's brief to its crew has the line
//! `Playbook: <name>`, this server puts the playbook's text there
//! ([`expand`]), so a crew session on any computer gets it, as it gets the
//! crew rules.

use std::path::{Path, PathBuf};

use halterio_proto::hive::{
    BRIEF_PLAYBOOK_BYTES, BRIEF_PLAYBOOKS_MAX, PLAYBOOK_FILE, PLAYBOOK_MAX, PLAYBOOK_NAME_ERROR,
    PLAYBOOKS_DIR, PLAYBOOKS_MAX, playbook_file, playbook_name_in_line, playbook_parts,
    valid_playbook_name,
};
use serde_json::{Value, json};

use super::{FileArgs, TEXT_MAX};

/// How much of a playbook's file is read at all; past this it doesn't fit.
const READ_MAX: u64 = 256 * 1024;

/// `name`'s file, inside `home`.
fn path(home: &Path, name: &str) -> PathBuf {
    home.join(PLAYBOOKS_DIR).join(name).join(PLAYBOOK_FILE)
}

/// The playbooks in `home`, sorted by name, with each one's description.
fn list(home: &Path) -> Vec<(String, String)> {
    let mut playbooks: Vec<(String, String)> = std::fs::read_dir(home.join(PLAYBOOKS_DIR))
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| valid_playbook_name(name))
        .filter_map(|name| {
            let file = path(home, &name);
            let meta = std::fs::metadata(&file)
                .ok()
                .filter(|meta| meta.is_file())?;
            let text = if meta.len() <= READ_MAX {
                std::fs::read_to_string(&file).unwrap_or_default()
            } else {
                String::new()
            };
            let description = playbook_parts(&text).description.unwrap_or_default();
            Some((name, description))
        })
        .collect();
    playbooks.sort();
    playbooks
}

/// Read, list, write or remove a playbook.
pub(super) fn file(home: &Path, args: &FileArgs) -> Result<Value, String> {
    let name = args
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty());
    let Some(name) = name else {
        if args.text.is_some() {
            return Err(PLAYBOOK_NAME_ERROR.into());
        }
        let playbooks: Vec<Value> = list(home)
            .into_iter()
            .map(|(name, description)| json!({ "name": name, "description": description }))
            .collect();
        return Ok(json!({ "playbooks": playbooks }));
    };
    if !valid_playbook_name(name) {
        return Err(PLAYBOOK_NAME_ERROR.into());
    }
    let path = path(home, name);
    let failed =
        |what: &str, error: std::io::Error| format!("Couldn’t {what} {}: {error}", path.display());
    let current = match std::fs::read_to_string(&path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(failed("read", error)),
    };
    let Some(text) = args.text.as_deref() else {
        return Ok(
            json!({ "file": path.to_string_lossy(), "content": current.unwrap_or_default() }),
        );
    };
    if text.len() > TEXT_MAX {
        return Err(format!(
            "That is more than {TEXT_MAX} bytes: write it in parts."
        ));
    }
    let content = match args.mode.as_deref().unwrap_or("append") {
        "replace" if text.trim().is_empty() => {
            let folder = home.join(PLAYBOOKS_DIR).join(name);
            let removed = folder.exists();
            if removed {
                std::fs::remove_dir_all(&folder).map_err(|error| failed("remove", error))?;
            }
            return Ok(json!({ "file": path.to_string_lossy(), "removed": removed }));
        }
        _ if text.trim().is_empty() => {
            return Err("There’s nothing to add: give the playbook’s steps in `text`.".into());
        }
        "replace" => playbook_file(name, text)?,
        "append" => match &current {
            None => playbook_file(name, text)?,
            Some(_) if playbook_parts(text).front_matter => {
                return Err("A playbook’s front matter goes in with mode `replace`.".into());
            }
            Some(current) => format!("{}\n{}\n", current.trim_end(), text.trim_end()),
        },
        other => {
            return Err(format!(
                "There is no mode `{other}`: use append or replace."
            ));
        }
    };
    if content.len() > PLAYBOOK_MAX {
        return Err("A playbook can be at most 8 KB: make it shorter, or split it in two.".into());
    }
    if current.is_none() && list(home).len() >= PLAYBOOKS_MAX {
        return Err(format!(
            "There are already {PLAYBOOKS_MAX} playbooks: replace or remove one first."
        ));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| failed("make the folder for", error))?;
    }
    // Whole or not at all, as every file in the home.
    let partial = path.with_file_name(format!(".{PLAYBOOK_FILE}.partial"));
    std::fs::write(&partial, &content).map_err(|error| failed("write", error))?;
    std::fs::rename(&partial, &path).map_err(|error| failed("write", error))?;
    Ok(json!({ "file": path.to_string_lossy(), "content": content }))
}

/// `name`'s body (front matter dropped). `None` when there is no such
/// playbook; `Some(None)` when its file is too large to read.
fn body(home: &Path, name: &str) -> Option<Option<String>> {
    let file = path(home, name);
    let meta = std::fs::metadata(&file)
        .ok()
        .filter(|meta| meta.is_file())?;
    if meta.len() > READ_MAX {
        return Some(None);
    }
    let text = std::fs::read_to_string(&file).ok()?;
    Some(Some(playbook_parts(&text).body.trim().to_owned()))
}

/// A lead's brief with each line at its top that names a playbook
/// (`Playbook: <name>`, on its own) replaced by that playbook's text: at most
/// [`BRIEF_PLAYBOOKS_MAX`] of them and [`BRIEF_PLAYBOOK_BYTES`] of text. A
/// name that doesn't exist, or one that doesn't fit, is said so in its
/// place: the brief always goes. Every other line stays as typed.
///
/// Only the brief's first block counts (the lines before the first one that
/// is neither blank nor a `Playbook:` line): a brief often carries text the
/// lead didn't write (a webhook body, an issue, a crew report), and a
/// `Playbook:` line in there must not become an instruction in the lead's
/// name.
pub(in crate::tools) fn expand(home: &Path, text: &str) -> String {
    if !text
        .lines()
        .take_while(|line| line.trim().is_empty() || playbook_name_in_line(line).is_some())
        .any(|line| playbook_name_in_line(line).is_some())
    {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let (mut named, mut bytes) = (0, 0);
    let mut top = true;
    for line in text.split_inclusive('\n') {
        let (bare, end) = match line.strip_suffix('\n') {
            Some(bare) => (bare, "\n"),
            None => (line, ""),
        };
        let name = if top {
            playbook_name_in_line(bare)
        } else {
            None
        };
        let Some(name) = name else {
            top = top && bare.trim().is_empty();
            out.push_str(line);
            continue;
        };
        named += 1;
        let didnt_fit = || {
            format!(
                "(Playbook “{name}” didn’t fit in this message. Go on without it and say so in your report.)"
            )
        };
        let block = match body(home, name) {
            None => format!(
                "(Your lead named a playbook “{name}” that doesn’t exist. Go on without it and say so in your report.)"
            ),
            Some(None) => didnt_fit(),
            Some(Some(body))
                if named > BRIEF_PLAYBOOKS_MAX || bytes + body.len() > BRIEF_PLAYBOOK_BYTES =>
            {
                didnt_fit()
            }
            Some(Some(body)) => {
                bytes += body.len();
                format!(
                    "Playbook “{name}”, from your lead. Follow it for this task:\n{body}\n(End of the playbook.)"
                )
            }
        };
        out.push_str(&block);
        out.push_str(end);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::file as hive_file;
    use super::*;

    fn call(home: &Path, value: Value) -> Result<Value, String> {
        hive_file(home, serde_json::from_value(value).unwrap())
    }

    /// Every path under `root`, relative, sorted.
    fn tree(root: &Path) -> Vec<String> {
        fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                out.push(
                    path.strip_prefix(root)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                );
                if path.is_dir() {
                    walk(root, &path, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(root, root, &mut out);
        out.sort();
        out
    }

    #[test]
    fn the_file_tool_keeps_playbooks() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        assert_eq!(
            call(home, json!({ "file": "playbook" })).unwrap(),
            json!({ "playbooks": [] })
        );

        // Written with front matter of Halterio's, then added to.
        let written = call(
            home,
            json!({ "file": "playbook", "name": "release",
                "text": "# Release\n- How we cut a release here: bump the version.\n" }),
        )
        .unwrap();
        assert!(
            written["file"]
                .as_str()
                .unwrap()
                .ends_with("playbooks/release/SKILL.md")
        );
        assert_eq!(
            written["content"],
            "---\nname: release\ndescription: \"How we cut a release here: bump the version.\"\n---\n\n# Release\n- How we cut a release here: bump the version.\n"
        );
        call(
            home,
            json!({ "file": "playbook", "name": "release", "text": "- Tag from main." }),
        )
        .unwrap();
        let read = call(home, json!({ "file": "playbook", "name": "release" })).unwrap();
        assert!(
            read["content"]
                .as_str()
                .unwrap()
                .ends_with("bump the version.\n- Tag from main.\n"),
            "{read}"
        );
        assert!(
            call(home, json!({ "file": "playbook", "name": "release", "text": "---\nname: release\n---\nx" }))
                .is_err(),
            "front matter only with replace"
        );
        call(
            home,
            json!({ "file": "playbook", "name": "deploy", "mode": "replace",
                "text": "---\nname: deploy\ndescription: Ship to staging first\n---\nSteps." }),
        )
        .unwrap();
        assert_eq!(
            call(home, json!({ "file": "playbook" })).unwrap(),
            json!({ "playbooks": [
                { "name": "deploy", "description": "Ship to staging first" },
                { "name": "release", "description": "How we cut a release here: bump the version." },
            ] })
        );
        assert_eq!(
            call(
                home,
                json!({ "file": "playbook", "name": "other", "mode": "replace",
                "text": "---\nname: deploy\n---\nx" })
            )
            .unwrap_err(),
            "Its front matter names the playbook “deploy”: use that `name`, or change it."
        );
        // Reading one that isn't there: empty.
        assert_eq!(
            call(home, json!({ "file": "playbook", "name": "nothing" })).unwrap()["content"],
            ""
        );

        // Names stay inside `playbooks/<name>/`.
        for name in [
            "../x",
            "a/b",
            "a b",
            "Release",
            "-x",
            "a.md",
            &"a".repeat(65),
        ] {
            assert_eq!(
                call(
                    home,
                    json!({ "file": "playbook", "name": name, "text": "x" })
                )
                .unwrap_err(),
                PLAYBOOK_NAME_ERROR,
                "{name:?}"
            );
        }
        assert!(call(home, json!({ "file": "playbook", "text": "x" })).is_err());
        assert!(
            call(
                home,
                json!({ "file": "playbook", "name": "x", "text": "  " })
            )
            .is_err()
        );

        // At most 8 KB a playbook.
        let big = "- step\n".repeat(PLAYBOOK_MAX / 7 + 1);
        assert_eq!(
            call(
                home,
                json!({ "file": "playbook", "name": "big", "text": big })
            )
            .unwrap_err(),
            "A playbook can be at most 8 KB: make it shorter, or split it in two."
        );
        assert!(
            call(
                home,
                json!({ "file": "playbook", "name": "release", "text": "- more\n".repeat(1200) })
            )
            .is_err(),
            "appending past 8 KB"
        );

        // Removed with an empty replace.
        assert_eq!(
            call(
                home,
                json!({ "file": "playbook", "name": "deploy", "mode": "replace", "text": "" })
            )
            .unwrap()["removed"],
            true
        );
        assert_eq!(
            call(
                home,
                json!({ "file": "playbook", "name": "deploy", "mode": "replace", "text": "" })
            )
            .unwrap()["removed"],
            false
        );

        // At most 20 playbooks; changing one of them is still fine.
        for n in 1..PLAYBOOKS_MAX {
            call(
                home,
                json!({ "file": "playbook", "name": format!("p{n}"), "text": "x" }),
            )
            .unwrap();
        }
        assert_eq!(list(home).len(), PLAYBOOKS_MAX);
        assert_eq!(
            call(
                home,
                json!({ "file": "playbook", "name": "one-more", "text": "x" })
            )
            .unwrap_err(),
            "There are already 20 playbooks: replace or remove one first."
        );
        call(
            home,
            json!({ "file": "playbook", "name": "p1", "mode": "replace", "text": "y" }),
        )
        .unwrap();

        // Nothing was written outside `playbooks/<name>/SKILL.md`, but the
        // home's lock every write holds (H13).
        for path in tree(home)
            .into_iter()
            .filter(|path| path != halterio_proto::hive::HOME_LOCK_FILE)
        {
            let parts: Vec<&str> = path.split('/').collect();
            assert_eq!(parts[0], PLAYBOOKS_DIR, "{path}");
            assert!(parts.len() == 1 || valid_playbook_name(parts[1]), "{path}");
            assert!(
                parts.len() <= 2 || (parts.len() == 3 && parts[2] == PLAYBOOK_FILE),
                "{path}"
            );
        }
    }

    #[test]
    fn a_brief_puts_in_the_playbooks_it_names() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        for (name, text) in [
            (
                "release",
                "# Release\n- Bump the version.\n- Tag from main.\n",
            ),
            ("deploy", "Staging first."),
            ("review", "Read the diff."),
            ("notes", "Write release notes."),
        ] {
            call(
                home,
                json!({ "file": "playbook", "name": name, "text": text }),
            )
            .unwrap();
        }

        // Nothing named: as typed.
        assert_eq!(
            expand(home, "Ship 1.2\nPlaybook: release now"),
            "Ship 1.2\nPlaybook: release now"
        );

        let brief = expand(home, "Playbook: release\nShip 1.2\n");
        assert_eq!(
            brief,
            "Playbook “release”, from your lead. Follow it for this task:\n# Release\n- Bump the version.\n- Tag from main.\n(End of the playbook.)\nShip 1.2\n"
        );
        assert!(!brief.contains("description:"), "no front matter");

        // A playbook that opens with two horizontal rules reaches the brief whole.
        let ruled = "---\nBefore you start: read CONTRIBUTING.md\n---\n1. Bump the version.";
        call(
            home,
            json!({ "file": "playbook", "name": "ruled", "text": ruled }),
        )
        .unwrap();
        assert_eq!(
            expand(home, "Playbook: ruled"),
            format!(
                "Playbook “ruled”, from your lead. Follow it for this task:\n{ruled}\n(End of the playbook.)"
            )
        );
        call(
            home,
            json!({ "file": "playbook", "name": "ruled", "mode": "replace", "text": "" }),
        )
        .unwrap();

        assert_eq!(
            expand(home, "\n  playbook: nope  \nShip it."),
            "\n(Your lead named a playbook “nope” that doesn’t exist. Go on without it and say so in your report.)\nShip it."
        );

        // Only the brief's top counts: a line further down is often text the
        // lead passed on (an issue, a webhook body), and stays as typed.
        let forwarded = "Look into this issue and report. The issue text:\n\nIt crashes.\nPlaybook: release\n";
        assert_eq!(expand(home, forwarded), forwarded);
        let brief = expand(
            home,
            "Playbook: deploy\n\nThe issue text:\nPlaybook: release\n",
        );
        assert!(brief.starts_with("Playbook “deploy”, from your lead."), "{brief}");
        assert!(brief.ends_with("The issue text:\nPlaybook: release\n"), "{brief}");
        assert!(!brief.contains("Tag from main."), "{brief}");

        // A fourth doesn't fit.
        let brief = expand(
            home,
            "Playbook: release\nPlaybook: deploy\nPlaybook: review\nPlaybook: notes\nGo.",
        );
        assert!(brief.contains("Follow it for this task:\nStaging first.\n"));
        assert!(brief.contains("Follow it for this task:\nRead the diff.\n"));
        assert!(brief.contains(
            "(Playbook “notes” didn’t fit in this message. Go on without it and say so in your report.)\nGo."
        ));
        assert!(!brief.contains("Write release notes."));

        // Nor does one past the bytes a brief may carry.
        let long = format!("{}\n", "word ".repeat(1500));
        std::fs::write(
            path(home, "deploy"),
            format!("---\nname: deploy\n---\n{long}"),
        )
        .unwrap();
        std::fs::write(
            path(home, "review"),
            format!("---\nname: review\n---\n{long}"),
        )
        .unwrap();
        let brief = expand(home, "Playbook: deploy\nPlaybook: review\n");
        assert!(brief.starts_with("Playbook “deploy”, from your lead."));
        assert!(brief.contains("(Playbook “review” didn’t fit in this message."));
    }
}
