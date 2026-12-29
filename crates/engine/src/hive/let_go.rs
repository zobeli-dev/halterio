//! The "Needs you" lines the person let go (H19), in the bug's guide: they
//! said no more about it, so the lead takes the line out of its digest. A
//! line put off until later isn't told: it comes back by itself.

use halterio_proto::hive::HiveNeeds;

use super::GuideContext;

pub(super) fn guide_section(cx: &GuideContext<'_>) -> Option<String> {
    cx.workspace
        .hive_needs()
        .iter()
        .find(|needs| needs.session_id == cx.bug.session_id)
        .and_then(section)
}

fn section(needs: &HiveNeeds) -> Option<String> {
    let gone: Vec<&str> = needs
        .items
        .iter()
        .filter(|item| {
            let key = halterio_proto::hive::need_key(item);
            needs
                .snoozed
                .iter()
                .any(|snooze| snooze.until_ms.is_none() && snooze.item == key)
        })
        .map(String::as_str)
        .collect();
    if gone.is_empty() {
        return None;
    }
    Some(format!(
        "## Let go\n\n\
The person let these Needs you lines go without an answer. Take them out of your digest, decide \
nothing from it, and don’t ask again in other words unless something changed:\n\n- {}\n",
        gone.join("\n- ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::hive::{NeedSnooze, need_key};

    #[test]
    fn only_lines_let_go_are_told() {
        let snooze = |item: &str, until_ms| NeedSnooze { item: need_key(item), until_ms };
        let mut needs = HiveNeeds {
            session_id: "b".into(),
            items: vec!["Merge #4 [Yes | No]".into(), "Name it".into(), "Pay".into()],
            updated_at: chrono::Utc::now(),
            from: Vec::new(),
            snoozed: vec![snooze("merge #4", None), snooze("Name it", Some(i64::MAX))],
        };
        let text = section(&needs).unwrap();
        assert!(text.ends_with("\n\n- Merge #4 [Yes | No]\n"), "{text}");
        assert!(!text.contains("Name it"));
        needs.snoozed.remove(0);
        assert_eq!(section(&needs), None);
    }
}
