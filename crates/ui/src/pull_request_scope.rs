//! What the pull request board lists beyond one repository's open pull
//! requests: every project's repositories at once (the sidebar's "All
//! projects"), and closed and merged pull requests on request.
//!
//! An aggregate listing asks each repository for its page and merges them,
//! so the board's sorting, grouping and search apply across repositories.

use std::collections::HashSet;

use halterio_proto::{ChangeRequestFilter, ChangeRequestPage};
use halterio_rpc::RpcError;

/// The board's repository while it lists every project's repositories.
/// Never a valid `owner/name`, so it can't name a real repository.
pub(crate) const ALL_REPOSITORIES: &str = "*";
pub(crate) const ALL_REPOSITORIES_LABEL: &str = "All repositories";
/// Projects the board looks up a repository for. Each costs a request to
/// the project's device.
pub(crate) const MAX_PROJECTS: usize = 24;

/// One listing request's outcome, whatever its scope.
#[derive(Debug)]
pub(crate) struct Fetched {
    pub page: Result<ChangeRequestPage, RpcError>,
    /// Aggregate scope: each repository with a further page, and its cursor.
    /// A single repository's cursor stays on the page.
    pub more: Vec<(String, String)>,
    /// Aggregate scope: repositories that failed while others loaded.
    pub failed: Vec<(String, Option<String>)>,
}

impl From<Result<ChangeRequestPage, RpcError>> for Fetched {
    fn from(page: Result<ChangeRequestPage, RpcError>) -> Self {
        Self {
            page,
            more: Vec::new(),
            failed: Vec::new(),
        }
    }
}

/// List one repository (`repositories` is `None`; `params` names it), or
/// each of `repositories` from its cursor and merge their pages.
pub(crate) async fn fetch_scope(
    engine: &crate::state::EngineHandle,
    params: serde_json::Value,
    repositories: Option<&[(String, Option<String>)]>,
) -> Fetched {
    let Some(repositories) = repositories else {
        return crate::pull_requests::fetch_page(engine, params)
            .await
            .into();
    };
    let requests = repositories.iter().map(|(repository, cursor)| {
        let mut params = params.clone();
        params["repository"] = repository.clone().into();
        if let Some(cursor) = cursor {
            params["after"] = cursor.clone().into();
        }
        async move {
            (
                (repository.clone(), cursor.clone()),
                crate::pull_requests::fetch_page(engine, params).await,
            )
        }
    });
    merge(futures::future::join_all(requests).await)
}

/// One page from every repository's replies: each pull request once, the
/// totals summed, aged as the oldest reply. Fails only when every
/// repository failed.
pub(crate) fn merge(
    replies: Vec<(
        (String, Option<String>),
        Result<ChangeRequestPage, RpcError>,
    )>,
) -> Fetched {
    let mut seen = HashSet::new();
    let mut merged = ChangeRequestPage::default();
    let mut total = 0;
    let mut loaded = false;
    let mut first_error = None;
    let mut more = Vec::new();
    let mut failed = Vec::new();
    for ((repository, cursor), reply) in replies {
        match reply {
            Ok(page) => {
                loaded = true;
                total += page.total_count.unwrap_or(page.items.len() as u64);
                merged.fetched_at = match (merged.fetched_at, page.fetched_at) {
                    (Some(left), Some(right)) => Some(left.min(right)),
                    (left, right) => left.or(right),
                };
                if let Some(next) = page.next_cursor {
                    more.push((repository, next));
                }
                merged.items.extend(
                    page.items
                        .into_iter()
                        .filter(|item| seen.insert(item.url.clone())),
                );
            }
            Err(error) => {
                first_error.get_or_insert(error);
                failed.push((repository, cursor));
            }
        }
    }
    if !loaded && let Some(error) = first_error {
        return Fetched::from(Err(error));
    }
    merged.total_count = Some(total);
    Fetched {
        page: Ok(merged),
        more,
        failed,
    }
}

/// The empty board's title and explanation for a loaded, empty listing.
pub(crate) fn empty_copy(
    filter: ChangeRequestFilter,
    include_closed: bool,
    aggregate: bool,
) -> (String, String) {
    let place = if aggregate {
        "your projects’ repositories"
    } else {
        "this repository"
    };
    match (filter, include_closed) {
        (ChangeRequestFilter::Authored, false) => (
            "No pull requests authored by you".into(),
            format!("Your open pull requests in {place} will appear here."),
        ),
        (ChangeRequestFilter::Authored, true) => (
            "No pull requests authored by you".into(),
            format!("Pull requests you opened in {place}, open or closed, will appear here."),
        ),
        (ChangeRequestFilter::Reviewing, false) => (
            "No reviews requested".into(),
            "Pull requests waiting for your review will appear here.".into(),
        ),
        (ChangeRequestFilter::Reviewing, true) => (
            "No reviews requested".into(),
            "Pull requests that asked for your review, open or closed, will appear here.".into(),
        ),
        (ChangeRequestFilter::All, false) => (
            "No open pull requests".into(),
            if aggregate {
                "Your projects’ repositories have no open pull requests. New ones will appear here."
                    .into()
            } else {
                "This repository has no open pull requests. New ones will appear here.".into()
            },
        ),
        (ChangeRequestFilter::All, true) => (
            "No pull requests".into(),
            if aggregate {
                "Your projects’ repositories have no open, closed or merged pull requests yet."
                    .into()
            } else {
                "This repository has no open, closed or merged pull requests yet.".into()
            },
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::{
        ChangeRequestListItem, ChangeRequestMergeability, ChangeRequestReviewDecision,
        ChangeRequestState,
    };

    fn item(repository: &str, number: u64) -> ChangeRequestListItem {
        ChangeRequestListItem {
            provider: "github".into(),
            author: Default::default(),
            head_ref_oid: String::new(),
            ci: Default::default(),
            viewer_did_author: None,
            viewer_review_requested: None,
            repository: repository.into(),
            number,
            title: format!("Pull request {number}"),
            url: format!("https://github.com/{repository}/pull/{number}"),
            state: ChangeRequestState::Open,
            is_draft: false,
            review_decision: ChangeRequestReviewDecision::Unknown,
            additions: 0,
            deletions: 0,
            mergeability: ChangeRequestMergeability::Unknown,
            created_at: chrono::DateTime::UNIX_EPOCH,
            updated_at: chrono::DateTime::UNIX_EPOCH,
        }
    }

    fn page(
        items: Vec<ChangeRequestListItem>,
        next: Option<&str>,
        total: Option<u64>,
        age_minutes: i64,
    ) -> ChangeRequestPage {
        ChangeRequestPage {
            items,
            next_cursor: next.map(str::to_owned),
            total_count: total,
            fetched_at: Some(
                chrono::DateTime::UNIX_EPOCH + chrono::TimeDelta::minutes(60 - age_minutes),
            ),
        }
    }

    fn key(repository: &str) -> (String, Option<String>) {
        (repository.into(), None)
    }

    #[test]
    fn aggregate_pages_merge_once_each_and_keep_every_cursor() {
        let fetched = merge(vec![
            (
                key("acme/app"),
                Ok(page(
                    vec![item("acme/app", 1), item("acme/app", 2)],
                    Some("Y3Vyc29yOjUw"),
                    Some(80),
                    1,
                )),
            ),
            // A renamed checkout's old name returns the same pull request.
            (
                key("acme/old-app"),
                Ok(page(vec![item("acme/app", 2)], None, None, 30)),
            ),
            (key("acme/docs"), Err(RpcError::Failed("offline".into()))),
        ]);
        let merged = fetched.page.unwrap();
        assert_eq!(
            merged
                .items
                .iter()
                .map(|item| (item.repository.as_str(), item.number))
                .collect::<Vec<_>>(),
            [("acme/app", 1), ("acme/app", 2)]
        );
        assert_eq!(merged.total_count, Some(81));
        assert_eq!(merged.next_cursor, None, "cursors are per repository");
        assert_eq!(
            merged.fetched_at,
            Some(chrono::DateTime::UNIX_EPOCH + chrono::TimeDelta::minutes(30)),
            "aged as the oldest reply"
        );
        assert_eq!(
            fetched.more,
            [("acme/app".to_owned(), "Y3Vyc29yOjUw".to_owned())]
        );
        assert_eq!(fetched.failed, [key("acme/docs")]);
    }

    #[test]
    fn aggregate_fails_only_when_every_repository_fails() {
        let fetched = merge(vec![
            (key("acme/app"), Err(RpcError::Failed("first".into()))),
            (key("acme/docs"), Err(RpcError::Closed)),
        ]);
        assert!(matches!(fetched.page, Err(RpcError::Failed(message)) if message == "first"));
        let empty = merge(Vec::new()).page.unwrap();
        assert!(empty.items.is_empty());
        assert_eq!(empty.total_count, Some(0));
    }

    #[test]
    fn empty_copy_names_the_scope_and_the_closed_toggle() {
        for filter in [
            ChangeRequestFilter::Authored,
            ChangeRequestFilter::Reviewing,
            ChangeRequestFilter::All,
        ] {
            let (_, open) = empty_copy(filter, false, false);
            let (_, closed) = empty_copy(filter, true, false);
            assert!(!open.contains("closed"), "{filter:?}: {open}");
            assert!(closed.contains("closed"), "{filter:?}: {closed}");
        }
        assert_eq!(
            empty_copy(ChangeRequestFilter::All, false, false).0,
            "No open pull requests"
        );
        assert_eq!(
            empty_copy(ChangeRequestFilter::All, true, false).0,
            "No pull requests"
        );
        assert!(
            empty_copy(ChangeRequestFilter::All, false, true)
                .1
                .starts_with("Your projects’ repositories have")
        );
        assert!(
            empty_copy(ChangeRequestFilter::Authored, true, true)
                .1
                .contains("your projects’ repositories")
        );
    }
}
