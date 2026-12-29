//! Answers the person can tap, in the guide (H10, docs/design/hive.md §5).
//!
//! A "Needs you" line may end with two or three short answers in square
//! brackets (`halterio_proto::hive::need_line`); every view draws them as
//! buttons, and a tap comes back to the lead as an ordinary message from the
//! person quoting the line. This section tells the lead the syntax and when to
//! use it rather than its question tool. It is its own section, after the
//! guide's files (where the digest is), so a rewrite of the digest's own
//! wording leaves it alone.

use halterio_proto::hive::{CHOICE_CHARS, DIGEST_FILE};

use super::GuideContext;

/// The guide's "Answers the person can tap" section.
pub fn section() -> String {
    format!(
        "## Answers the person can tap\n\n\
A decision you can't go on without is a question: ask it with your tool for asking the user. \
One you can wait on goes under Needs you in {DIGEST_FILE}, and when its answer is one of two or \
three short options, end the line with them in square brackets, split by |: `Ship the Safari \
fix behind a flag, or to everyone? [Behind a flag | To everyone]`. Halterio shows them as \
buttons; the person's tap comes back as a message from them quoting the line, then the answer. \
Keep each answer to {CHOICE_CHARS} characters at most, and take the line out once it's answered. \
If you would pick one of them, mark it: `The test is flaky since #41. Fix it, or quarantine it? \
[Fix first (suggested) | Quarantine]`. At most one, and only when the line says why.\n"
    )
}

/// [`super::GuideSection`]: the same for every bug.
pub(super) fn guide_section(_: &GuideContext<'_>) -> Option<String> {
    Some(section())
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::hive::need_line;

    #[test]
    fn the_guide_says_how_to_offer_answers_and_when_to_ask_instead() {
        let text = section();
        assert!(text.starts_with("## Answers the person can tap\n"));
        assert!(text.contains("square brackets, split by |"));
        assert!(text.contains("you can't go on without is a question"));
        assert!(text.contains("quoting the line"));
        // Its example is a line the views draw as buttons.
        let example = text
            .split('`')
            .nth(1)
            .expect("the example is in backticks");
        assert_eq!(
            need_line(example).choices,
            ["Behind a flag", "To everyone"]
        );
        // And so is the one with a suggested answer.
        let suggested = need_line(text.split('`').nth(3).unwrap());
        assert_eq!(suggested.choices, ["Fix first", "Quarantine"]);
        assert_eq!(suggested.suggested, Some(0));
    }

    /// What `prepare` writes: this section once, between the guide and the
    /// purpose.
    #[tokio::test]
    async fn prepare_writes_it_into_the_guide() {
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
        let lead = super::super::prepare(&workspace, &data, "d", "b").unwrap();
        let guide = std::fs::read_to_string(lead.home.join(super::super::GUIDE_FILE)).unwrap();
        assert_eq!(guide.matches("## Answers the person can tap").count(), 1, "{guide}");
        assert!(guide.contains(section().trim_end()));
        let answers = guide.find("## Answers the person can tap").unwrap();
        assert!(guide.find("## Your files").unwrap() < answers);
        assert!(answers < guide.find("## What you are for").unwrap());
    }
}
