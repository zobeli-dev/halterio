//! H15: a lead's brief tells its crew how to sign a pull request and its
//! comments, so a comment the crew writes as the person (with the marker)
//! never wakes the bug again (`halterio_proto::hive_outside`). Told, not enforced: Halterio
//! doesn't edit pull requests.

/// The lead's `text` with the attribution line before it, so that in the
/// brief it sits beside the report shape. `name` is the bug's (its
/// session's title); without one the line says "a Hive crew".
pub(crate) fn with_attribution(text: &str, name: Option<&str>) -> String {
    let line = halterio_proto::hive_outside::attribution_line(name.unwrap_or_default());
    let marker = halterio_proto::hive_outside::ATTRIBUTION_MARKER;
    format!(
        "If you open a pull request, end its body with this line: {line}\nEnd any pull request \
comment you write with `{marker}`.\n\n{text}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_brief_says_how_to_sign_a_pull_request() {
        let brief = super::super::brief(
            Some("- Never push."),
            &with_attribution("Fix the login test.", Some("Scout")),
        );
        assert!(
            brief.starts_with(
                "Rules for this crew:\n- Never push.\n\nIn your `report_result` summary"
            )
        );
        assert!(brief.contains(
            "\n\nIf you open a pull request, end its body with this line: Opened by Scout’s crew in \
Halterio. <!-- halterio-hive -->\nEnd any pull request comment you write with \
`<!-- halterio-hive -->`.\n\nFix the login test."
        ));
        assert!(
            brief.ends_with("Fix the login test."),
            "the lead's text stays last"
        );
        assert!(with_attribution("x", None).contains("Opened by a Hive crew in Halterio."));
    }
}
