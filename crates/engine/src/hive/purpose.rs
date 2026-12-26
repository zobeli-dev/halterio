//! What a bug is for, in its guide (H6, docs/design/hive.md §5).
//!
//! The purpose is the bug's row's (`purpose`, set in the dialog or by the
//! lead with `hive_file purpose`), so the engine, not the agent, keeps it:
//! it is written into `LEAD.md` before every run, and a purpose changed on
//! another device reaches the lead at its next turn. The line is
//! [`PURPOSE_LINE`], which the bug's Halterio server reads back.

use halterio_proto::hive::{PURPOSE_LINE, PURPOSE_UNSAVED};

use super::GuideContext;

/// The guide's "What you are for" section, for `purpose` (none yet: how to
/// save it once the person says).
pub fn section(purpose: Option<&str>) -> String {
    let line = PURPOSE_LINE.trim_end();
    match purpose.and_then(halterio_proto::hive::clean_purpose) {
        Some(purpose) => format!(
            "## What you are for\n\n\
{line} {purpose}\n\n\
Halterio keeps this, shows it under your name on every device and puts it here before every \
turn. When the person tells you something new about what you are for, save it in one sentence \
with the Halterio `hive_file` tool, file `purpose`: it replaces this.\n"
        ),
        None => format!(
            "## What you are for\n\n\
{line} {PURPOSE_UNSAVED}. As soon as the person has told you, save it in one sentence with the \
Halterio `hive_file` tool, file `purpose`. Halterio shows it under your name on every device \
and puts it here before every turn.\n"
        ),
    }
}

/// [`super::GuideSection`]: the bug's row's purpose.
pub(super) fn guide_section(cx: &GuideContext<'_>) -> Option<String> {
    Some(section(cx.bug.purpose.as_deref()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::hive::purpose_from_guide;

    #[test]
    fn the_guide_says_what_the_bug_is_for_or_how_to_save_it() {
        let set = section(Some("Keep it green"));
        assert!(set.contains("What you are for: Keep it green\n"), "{set}");
        assert_eq!(purpose_from_guide(&set).as_deref(), Some("Keep it green"));
        assert!(set.contains("file `purpose`"));

        let unset = section(None);
        assert!(
            unset.contains("What you are for: not saved yet."),
            "{unset}"
        );
        assert!(unset.contains("file `purpose`"));
        assert_eq!(purpose_from_guide(&unset), None);
        assert_eq!(section(Some("   ")), unset, "blank is none");
    }

    /// What `prepare` writes: the guide, then this section once, read from
    /// the row before each run.
    #[tokio::test]
    async fn prepare_writes_the_rows_purpose_after_the_guide() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = crate::workspace_host::WorkspaceHost::open(
            std::sync::Arc::new(halterio_sync::DocsStore::open(&dir.path().join("docs")).unwrap()),
            crate::workspace_host::WorkspaceHostConfig {
                device_id: "d".into(),
                device_name: "Test device".into(),
                platform: "macos".into(),
                org_id: "test-org".into(),
                user_id: "test-user".into(),
                edge: None,
                local_only: false,
            },
        )
        .unwrap();
        workspace
            .create_chat("b", None, Some("d"), None, Some("/tmp".into()))
            .unwrap();
        workspace.rename_chat("b", "Checkout").unwrap();
        workspace
            .set_hive_bug("b", halterio_proto::hive::Species::Ant, &[], &[])
            .unwrap();
        let data = dir.path().join("data");
        let guide = |workspace: &crate::workspace_host::WorkspaceHost| {
            let lead = super::super::prepare(workspace, &data, "d", "b").unwrap();
            std::fs::read_to_string(lead.home.join(super::super::GUIDE_FILE)).unwrap()
        };

        let unset = guide(&workspace);
        assert!(unset.starts_with("# How Checkout leads"));
        assert!(unset.contains("do one small piece"));
        assert_eq!(unset.matches("## What you are for").count(), 1);
        // Later sections (H12's crew) follow it.
        assert!(unset.contains(section(None).trim_end()), "{unset}");
        assert_eq!(purpose_from_guide(&unset), None);

        workspace.set_hive_purpose("b", "Keep it green").unwrap();
        let set = guide(&workspace);
        assert_eq!(set.matches("## What you are for").count(), 1, "{set}");
        assert_eq!(purpose_from_guide(&set).as_deref(), Some("Keep it green"));
        assert!(set.contains(section(Some("Keep it green")).trim_end()));
    }
}
