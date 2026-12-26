//! A bug's rules edited by hand in its Overview (`WriteHiveFile`,
//! docs/design/hive.md §6). Only the two rule files can be written this way,
//! and a write names the exact text it was made from, so an edit never
//! overwrites what the lead wrote in the meantime. The engine, the desktop
//! app and the web app share these names and sentences.

/// The files a person may edit. Everything else in a bug's home is the
/// agent's or Halterio's.
pub const EDITABLE_FILES: [&str; 2] = ["RULES.md", "CREW.md"];

/// How large an edited file may be: the size the lead's `hive_file` tool
/// keeps a file under.
pub const EDIT_MAX: usize = 128 * 1024;

/// The host's refusals, word for word (`RpcError::Failed`).
pub const EDIT_NOT_EDITABLE: &str = "Only RULES.md and CREW.md can be edited here.";
pub const EDIT_NOT_A_BUG: &str = "That session isn’t in the Hive on this computer.";
pub const EDIT_TOO_LARGE: &str = "That is more than 128 KB. Make it shorter.";
pub const EDIT_CONFLICT: &str =
    "It changed since you opened it. Load the new version, then make your edit again.";

/// Whether `name` is one of [`EDITABLE_FILES`], compared whole.
pub fn editable(name: &str) -> bool {
    EDITABLE_FILES.contains(&name)
}

/// `name` as the constant it equals, so a caller's string is never what is
/// joined to a path.
pub fn editable_file(name: &str) -> Option<&'static str> {
    EDITABLE_FILES.into_iter().find(|file| *file == name)
}

/// What is saved for `content`: its trailing whitespace dropped and one
/// newline at the end, as the lead's own `replace` writes.
pub fn edited_text(content: &str) -> String {
    format!("{}\n", content.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_two_rule_files_are_editable() {
        assert!(editable("RULES.md") && editable("CREW.md"));
        for name in [
            "NOTES.md",
            "DIGEST.md",
            "LEAD.md",
            "reports/a.md",
            "../RULES.md",
            "./RULES.md",
            "RULES.md/",
            "rules.md",
            "RULES.md\0",
            "",
        ] {
            assert!(!editable(name), "{name:?}");
            assert_eq!(editable_file(name), None, "{name:?}");
        }
        assert_eq!(editable_file("CREW.md"), Some("CREW.md"));
    }

    #[test]
    fn an_edit_ends_with_one_newline() {
        assert_eq!(edited_text("# Rules\n- Never push.\n\n\n"), "# Rules\n- Never push.\n");
        assert_eq!(edited_text("- One"), "- One\n");
        assert_eq!(edited_text(""), "\n");
    }
}
