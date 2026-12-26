//! H16: what a lead is told about a message the person handed it from
//! another session (`halterio_proto::hive_handoff`). The message's own header
//! says where it came from; this line says what to do with it.

use super::{GUIDE_FILE, RULES_FILE};

/// The line [`super::lead_prompt`] adds to a handed-over message.
pub(super) fn lead_line(name: &str, home: &str) -> String {
    format!(
        "[Halterio: you are {name}, a lead in the Hive. Your guide is {home}/{GUIDE_FILE}: read \
it if you haven't in this session, and follow {RULES_FILE} beside it. The person handed you this \
from another session: take it on as a lead would, read that session if you need more, and save \
a rule only if the message says it is one. Nobody typed this line.]"
    )
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use halterio_proto::hive_handoff::handoff_message;

    #[test]
    fn a_lead_takes_a_handed_over_message_on() {
        let sent = handoff_message(
            "[@Scout](halterio-hive:bug-1) the login test flakes.",
            Some(("Fix login", "0123abcd-ef")),
        );
        let told =
            super::super::lead_prompt(&sent, "Scout", Path::new("/data/hive/bug-1")).unwrap();
        assert_eq!(
            told,
            format!(
                "{sent}\n\n[Halterio: you are Scout, a lead in the Hive. Your guide is \
/data/hive/bug-1/LEAD.md: read it if you haven't in this session, and follow RULES.md beside it. \
The person handed you this from another session: take it on as a lead would, read that session \
if you need more, and save a rule only if the message says it is one. Nobody typed this line.]"
            )
        );
        // Anything else the person types still gets the default line.
        let plain = super::super::lead_prompt("Ship it.", "Scout", Path::new("/h")).unwrap();
        assert!(
            plain.contains("If this message gives you a rule"),
            "{plain}"
        );
        assert!(!plain.contains("handed you this"));
    }

    #[test]
    fn a_crew_session_leaves_a_handed_over_message_alone() {
        let sent = handoff_message("Look.", None);
        assert_eq!(
            super::super::crew_prompt(&sent, "Scout", "- Never push."),
            None
        );
        assert!(super::super::crew_prompt("Look.", "Scout", "- Never push.").is_some());
    }
}
