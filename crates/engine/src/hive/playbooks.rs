//! A bug's own playbooks on its host (H17, docs/design/hive.md §5):
//! `playbooks/<name>/SKILL.md` in its home, written by the lead with
//! `hive_file` (the bug's Halterio server, `halterio_mcp::tools::hive`), which
//! also puts one into a brief that names it. Here: the Overview's listing and
//! reading of them, and the guide's list of them, so the lead knows the names.
//!
//! Nothing here installs a playbook as a skill, or puts one in a skill root:
//! a playbook reaches a crew session through its brief only.

use std::path::Path;

use halterio_proto::hive::{
    HomeFile, PLAYBOOK_FILE, PLAYBOOKS_DIR, playbook_parts, valid_playbook_name,
};

use super::{GuideContext, PREVIEW_CHARS, home_file};

/// How much of a playbook is read for its description.
const READ_MAX: u64 = 256 * 1024;

/// `playbooks/<name>/SKILL.md`, as `HiveFiles` names it.
fn file_name(name: &str) -> String {
    format!("{PLAYBOOKS_DIR}/{name}/{PLAYBOOK_FILE}")
}

/// Whether `name` (as `HiveFiles` gets it) is a playbook's file.
pub(super) fn is_file_name(name: &str) -> bool {
    name.strip_prefix(PLAYBOOKS_DIR)
        .and_then(|rest| rest.strip_prefix('/'))
        .and_then(|rest| rest.strip_suffix(PLAYBOOK_FILE))
        .and_then(|rest| rest.strip_suffix('/'))
        .is_some_and(valid_playbook_name)
}

/// The names of `home`'s playbooks, sorted: folders with a valid name and a
/// regular `SKILL.md`.
fn names(home: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(home.join(PLAYBOOKS_DIR))
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| valid_playbook_name(name))
        .filter(|name| home.join(file_name(name)).is_file())
        .collect();
    names.sort();
    names
}

/// `home`'s playbooks as the Overview lists them, sorted by name, each
/// card's preview without the front matter.
pub(super) fn files(home: &Path) -> Vec<HomeFile> {
    names(home)
        .into_iter()
        .filter_map(|name| {
            let mut file = home_file(home, &file_name(&name))?;
            let text = std::fs::read_to_string(home.join(&file.name)).unwrap_or_default();
            file.preview = playbook_parts(&text)
                .body
                .chars()
                .take(PREVIEW_CHARS)
                .collect();
            Some(file)
        })
        .collect()
}

/// `home`'s playbooks with their descriptions (from the front matter;
/// empty when it has none on one line).
pub fn playbooks(home: &Path) -> Vec<(String, String)> {
    names(home)
        .into_iter()
        .map(|name| {
            let path = home.join(file_name(&name));
            let small = std::fs::metadata(&path).is_ok_and(|meta| meta.len() <= READ_MAX);
            let text = small
                .then(|| std::fs::read_to_string(&path).ok())
                .flatten()
                .unwrap_or_default();
            let description = playbook_parts(&text).description.unwrap_or_default();
            (name, description)
        })
        .collect()
}

/// The guide's "Your playbooks": a line each, when the bug has any.
pub(super) fn guide_section(cx: &GuideContext<'_>) -> Option<String> {
    section(cx.home)
}

fn section(home: &Path) -> Option<String> {
    let playbooks = playbooks(home);
    if playbooks.is_empty() {
        return None;
    }
    let mut text = String::from(
        "## Your playbooks\n\nPut `Playbook: <name>` on a line of its own at the top of a brief and \
Halterio puts that playbook there.\n\n",
    );
    for (name, description) in playbooks {
        // One line each, whatever a hand edit left in the description.
        let description = description.split_whitespace().collect::<Vec<_>>().join(" ");
        if description.is_empty() {
            text.push_str(&format!("- {name}\n"));
        } else {
            text.push_str(&format!("- {name}: {description}\n"));
        }
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(home: &Path, name: &str, text: &str) {
        let path = home.join(file_name(name));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn a_home_lists_and_serves_its_playbooks() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("hive").join("chat-1");
        super::super::ensure_home(&home, "Checkout").unwrap();
        super::super::save_report(
            dir.path(),
            "chat-1",
            "0f3a91c2ffff",
            Some("Fix it"),
            "Done.",
        )
        .unwrap();
        write(
            &home,
            "release",
            "---\nname: release\ndescription: \"How we cut a release here\"\n---\n\n# Release\n- Tag from main.\n",
        );
        write(&home, "audit", "No front matter.\n");
        // Not playbooks: a bad folder name, a folder without SKILL.md.
        write(&home, "Bad Name", "x");
        std::fs::create_dir_all(home.join("playbooks/empty")).unwrap();
        std::fs::write(home.join("playbooks/stray.md"), "x").unwrap();

        let listed = super::super::list(&home);
        let names: Vec<&str> = listed.files.iter().map(|file| file.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "DIGEST.md",
                "RULES.md",
                "CREW.md",
                "NOTES.md",
                "playbooks/audit/SKILL.md",
                "playbooks/release/SKILL.md",
                "reports/fix-it-0f3a91c2.md",
            ]
        );
        assert_eq!(
            listed.files[5].preview, "# Release\n- Tag from main.\n",
            "no front matter"
        );
        assert_eq!(listed.files[4].preview, "No front matter.\n");

        let read = super::super::read(&home, "playbooks/release/SKILL.md").unwrap();
        assert!(
            read.content.starts_with("---\nname: release\n"),
            "the file whole"
        );
        for name in [
            "playbooks/../RULES.md",
            "playbooks/a b/SKILL.md",
            "playbooks/Bad Name/SKILL.md",
            "playbooks/x/other.md",
            "playbooks/release/../../RULES.md",
            "playbooks/stray.md",
            "playbooks//SKILL.md",
            "playbooks/release/SKILL.md/x",
        ] {
            assert!(super::super::read(&home, name).is_none(), "{name}");
        }

        assert_eq!(
            playbooks(&home),
            [
                ("audit".to_owned(), String::new()),
                ("release".to_owned(), "How we cut a release here".to_owned()),
            ]
        );
    }

    #[test]
    fn the_guide_lists_playbooks() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        assert_eq!(section(home), None, "none yet");
        std::fs::create_dir_all(home.join("playbooks")).unwrap();
        assert_eq!(section(home), None, "an empty folder");
        write(
            home,
            "release",
            &halterio_proto::hive::playbook_file("release", "How we cut a release here\n- Tag.")
                .unwrap(),
        );
        write(home, "audit", "---\nname: audit\n---\nBody");
        assert_eq!(
            section(home).unwrap(),
            "## Your playbooks\n\nPut `Playbook: <name>` on a line of its own at the top of a brief \
and Halterio puts that playbook there.\n\n- audit\n- release: How we cut a release here\n"
        );
    }

    /// What Halterio writes is a skill, read the same by the agents' skill
    /// reader as by Halterio's own, and a folder the skills manager accepts.
    #[test]
    fn what_halterio_writes_is_a_skill() {
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in [
            (
                "release",
                "# Release\n\n- How we cut a release here.\n- Tag from main.\n",
            ),
            (
                "quotes",
                "Say \"ship it\" with C:\\path\\to, then: done # not a comment",
            ),
            ("headings-only", "# Cut a release\n## Then\n"),
            ("123", "Numbers are names too."),
            ("null", "---- not front matter\nA line."),
            ("long", &format!("{}\n", "word ".repeat(100))),
            ("unicode", "Löse das “Problem” — schnell…"),
        ] {
            let file = halterio_proto::hive::playbook_file(name, text).unwrap();
            let path = dir.path().join(file_name(name));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, &file).unwrap();
            let skill = halterio_harness::read_skill_file(&path)
                .unwrap()
                .unwrap_or_else(|| panic!("{name}: not read as a skill:\n{file}"));
            let parts = playbook_parts(&file);
            assert_eq!(skill.name, name);
            assert_eq!(parts.name.as_deref(), Some(name));
            assert_eq!(
                Some(skill.description.as_str()),
                parts.description.as_deref(),
                "{name}:\n{file}"
            );
            assert!(!skill.description.is_empty(), "{name}");
            crate::skills_manager::check_name(name).unwrap();
        }
    }
}
