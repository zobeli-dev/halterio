//! The Summary tab's Review row (DAN-106). The "Current assessment" card is
//! gone: the overview, the checks and the merge card say the same things.

/// The overview's Review row value for GitHub's review decision.
pub(crate) fn review_value(decision: &str) -> String {
    if decision.is_empty() {
        // GitHub reports no decision when the base branch doesn't require
        // reviews; a refresh doesn't change it.
        "No review required".into()
    } else {
        decision.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_review_decision_reads_as_none_required() {
        assert_eq!(review_value(""), "No review required");
        assert_eq!(review_value("APPROVED"), "APPROVED");
    }
}
