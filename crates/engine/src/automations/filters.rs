//! PR trigger filters (automations.md §4.2): fields, operators, and the
//! rule that every filter must match.

use halterio_proto::automations::{Filter, FilterField, FilterOp, FilterValue};

use super::triggers::PullRequest;

/// Check a filter for saving: the regex compiles, booleans compare to booleans.
pub(crate) fn validate(filter: &Filter) -> Result<(), String> {
    if filter.op == FilterOp::Matches {
        for pattern in filter.value.items() {
            compile(&pattern)?;
        }
    }
    if matches!(filter.field, FilterField::Draft | FilterField::Merged) {
        let ok = match &filter.value {
            FilterValue::Bool(_) => true,
            FilterValue::Text(t) => t == "true" || t == "false",
            FilterValue::List(_) => false,
        };
        if !ok || filter.op != FilterOp::Equals {
            return Err(format!(
                "{:?} compares with equals true or false",
                filter.field
            ));
        }
    }
    if matches!(filter.op, FilterOp::OneOf | FilterOp::NotOneOf) && filter.value.items().is_empty()
    {
        return Err("one_of and not_one_of need at least one value".into());
    }
    Ok(())
}

fn compile(pattern: &str) -> Result<regex::Regex, String> {
    // A full match, like Claude's filters: anchor the whole pattern.
    regex::Regex::new(&format!("^(?:{pattern})$"))
        .map_err(|err| format!("Invalid pattern {pattern:?}: {err}"))
}

/// Every filter matches `pr`. `me` resolves the `@me` author value.
pub(crate) fn all_match(filters: &[Filter], pr: &PullRequest, me: Option<&str>) -> bool {
    filters.iter().all(|filter| matches(filter, pr, me))
}

pub(crate) fn matches(filter: &Filter, pr: &PullRequest, me: Option<&str>) -> bool {
    let values: Vec<String> = match filter.field {
        FilterField::Author => vec![pr.author.clone()],
        FilterField::Title => vec![pr.title.clone()],
        FilterField::Body => vec![pr.body.clone()],
        FilterField::Base => vec![pr.base.clone()],
        FilterField::Head => vec![pr.head.clone()],
        FilterField::Labels => pr.labels.clone(),
        FilterField::Draft => vec![pr.draft.to_string()],
        FilterField::Merged => vec![pr.merged.to_string()],
        FilterField::AuthorAssociation => vec![pr.author_association.clone()],
    };
    // Logins and associations compare without case; `@me` is the gh user.
    let fold = matches!(
        filter.field,
        FilterField::Author | FilterField::AuthorAssociation
    );
    let normalize = |text: &str| -> String {
        let text = if filter.field == FilterField::Author && text == "@me" {
            me.unwrap_or("@me")
        } else {
            text
        };
        if fold {
            text.to_lowercase()
        } else {
            text.to_string()
        }
    };
    let values: Vec<String> = values.iter().map(|v| normalize(v)).collect();
    let wanted: Vec<String> = filter.value.items().iter().map(|v| normalize(v)).collect();
    let first = wanted.first().cloned().unwrap_or_default();
    match filter.op {
        FilterOp::Equals => values.contains(&first),
        FilterOp::Contains => values.iter().any(|v| v.contains(&first)),
        FilterOp::StartsWith => values.iter().any(|v| v.starts_with(&first)),
        FilterOp::OneOf => values.iter().any(|v| wanted.contains(v)),
        FilterOp::NotOneOf => !values.iter().any(|v| wanted.contains(v)),
        FilterOp::Matches => {
            let patterns: Vec<regex::Regex> = filter
                .value
                .items()
                .iter()
                .filter_map(|p| compile(p).ok())
                .collect();
            values
                .iter()
                .any(|v| patterns.iter().any(|re| re.is_match(v)))
        }
    }
}

/// Glob match with `*` (any run, `/` included) and `?` (one character).
pub(crate) fn glob(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::automations::default_pr_filters;

    fn pr() -> PullRequest {
        PullRequest {
            number: 12,
            title: "Fix the flaky login test".into(),
            body: "Closes #3".into(),
            url: "https://github.com/o/r/pull/12".into(),
            author: "Octocat".into(),
            author_association: "MEMBER".into(),
            base: "main".into(),
            head: "fix/login".into(),
            head_sha: "abc".into(),
            labels: vec!["bug".into(), "ci".into()],
            draft: false,
            merged: false,
            ..Default::default()
        }
    }

    fn filter(field: FilterField, op: FilterOp, value: FilterValue) -> Filter {
        Filter { field, op, value }
    }

    #[test]
    fn operators() {
        let pr = pr();
        let text = |s: &str| FilterValue::Text(s.into());
        let list =
            |items: &[&str]| FilterValue::List(items.iter().map(|s| s.to_string()).collect());
        let cases = [
            (
                filter(FilterField::Author, FilterOp::Equals, text("octocat")),
                true,
            ),
            (
                filter(FilterField::Author, FilterOp::Equals, text("@me")),
                true,
            ),
            (
                filter(FilterField::Title, FilterOp::Contains, text("flaky")),
                true,
            ),
            (
                filter(FilterField::Title, FilterOp::Contains, text("Flaky")),
                false,
            ),
            (
                filter(FilterField::Head, FilterOp::StartsWith, text("fix/")),
                true,
            ),
            (
                filter(FilterField::Base, FilterOp::OneOf, list(&["main", "dev"])),
                true,
            ),
            (
                filter(FilterField::Base, FilterOp::NotOneOf, list(&["main"])),
                false,
            ),
            (
                filter(FilterField::Labels, FilterOp::OneOf, list(&["ci"])),
                true,
            ),
            (
                filter(FilterField::Labels, FilterOp::NotOneOf, list(&["wip"])),
                true,
            ),
            (
                filter(FilterField::Title, FilterOp::Matches, text("Fix .*")),
                true,
            ),
            // A full match: a substring is not enough.
            (
                filter(FilterField::Title, FilterOp::Matches, text("flaky")),
                false,
            ),
            (
                filter(
                    FilterField::Draft,
                    FilterOp::Equals,
                    FilterValue::Bool(false),
                ),
                true,
            ),
            (
                filter(
                    FilterField::Merged,
                    FilterOp::Equals,
                    FilterValue::Bool(true),
                ),
                false,
            ),
        ];
        for (filter, expected) in cases {
            assert_eq!(
                matches(&filter, &pr, Some("octocat")),
                expected,
                "{filter:?}"
            );
        }
    }

    #[test]
    fn strangers_fail_the_default_filter() {
        let mut pr = pr();
        assert!(all_match(&default_pr_filters(), &pr, None));
        pr.author_association = "NONE".into();
        assert!(!all_match(&default_pr_filters(), &pr, None));
        pr.author_association = "FIRST_TIME_CONTRIBUTOR".into();
        assert!(!all_match(&default_pr_filters(), &pr, None));
    }

    #[test]
    fn validation() {
        assert!(
            validate(&filter(
                FilterField::Title,
                FilterOp::Matches,
                FilterValue::Text("(".into())
            ))
            .is_err()
        );
        assert!(
            validate(&filter(
                FilterField::Draft,
                FilterOp::Contains,
                FilterValue::Bool(true)
            ))
            .is_err()
        );
        assert!(
            validate(&filter(
                FilterField::Labels,
                FilterOp::OneOf,
                FilterValue::List(vec![])
            ))
            .is_err()
        );
        assert!(validate(&default_pr_filters()[0]).is_ok());
    }

    #[test]
    fn globs() {
        assert!(glob("main", "main"));
        assert!(!glob("main", "main2"));
        assert!(glob("release/*", "release/1.2"));
        assert!(glob("v*", "v1.0.0"));
        assert!(glob("origin/*", "origin/feature/x"));
        assert!(glob("v?.0", "v1.0"));
        assert!(!glob("v?.0", "v10.0"));
    }
}
