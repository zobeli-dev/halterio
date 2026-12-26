//! How close an open pull request is to merging, for the board's "Closest to
//! merging" sort (T20). Only the list's own facts count: no extra `gh` call
//! per row. A fact GitHub didn't report (CI, mergeability, review decision)
//! puts the pull request in the middle and never makes it look ready.

use halterio_proto::change_request_assessment::CiState;
use halterio_proto::{
    ChangeRequestListItem, ChangeRequestMergeability, ChangeRequestReviewDecision,
    ChangeRequestState,
};

/// Ordered from furthest to closest, so a descending sort lists the pull
/// requests nearest to merging first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum MergeReadiness {
    /// Closed or merged: nothing left to merge.
    NotOpen,
    Draft,
    Conflicts,
    /// Failing checks or changes requested.
    Blocked,
    /// Checks pending, or a fact GitHub didn't report.
    Unsettled,
    /// Checks passed and mergeable, but GitHub reported no review decision
    /// (a repository that doesn't require reviews). Above pending checks so
    /// the sort still does something there, below every known review state.
    ChecksPassedNoReviewDecision,
    /// Awaiting review, checks passed, mergeable.
    AwaitingReview,
    /// Approved and mergeable, checks still running.
    ApprovedChecksPending,
    /// Approved, checks passed, mergeable.
    Ready,
}

/// Checks that don't stand in the way: passed, skipped, or none configured.
fn checks_clear(state: CiState) -> bool {
    matches!(
        state,
        CiState::Passed | CiState::Skipped | CiState::NoChecks
    )
}

pub(crate) fn merge_readiness(item: &ChangeRequestListItem) -> MergeReadiness {
    if item.state != ChangeRequestState::Open {
        return MergeReadiness::NotOpen;
    }
    if item.is_draft {
        return MergeReadiness::Draft;
    }
    if item.mergeability == ChangeRequestMergeability::Conflicting {
        return MergeReadiness::Conflicts;
    }
    if item.ci.state == CiState::Failed
        || item.review_decision == ChangeRequestReviewDecision::ChangesRequested
    {
        return MergeReadiness::Blocked;
    }
    if item.mergeability != ChangeRequestMergeability::Mergeable {
        return MergeReadiness::Unsettled;
    }
    match (item.review_decision, item.ci.state) {
        (ChangeRequestReviewDecision::Approved, ci) if checks_clear(ci) => MergeReadiness::Ready,
        (ChangeRequestReviewDecision::Approved, CiState::Pending) => {
            MergeReadiness::ApprovedChecksPending
        }
        (ChangeRequestReviewDecision::ReviewRequired, ci) if checks_clear(ci) => {
            MergeReadiness::AwaitingReview
        }
        (ChangeRequestReviewDecision::Unknown, ci) if checks_clear(ci) => {
            MergeReadiness::ChecksPassedNoReviewDecision
        }
        _ => MergeReadiness::Unsettled,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(
        review: ChangeRequestReviewDecision,
        ci: CiState,
        mergeability: ChangeRequestMergeability,
    ) -> ChangeRequestListItem {
        let mut item: ChangeRequestListItem = serde_json::from_value(serde_json::json!({
            "provider": "github",
            "repository": "owner/repo",
            "number": 1,
            "title": "Pull request",
            "url": "https://github.com/owner/repo/pull/1",
            "state": "open",
            "isDraft": false,
            "reviewDecision": "unknown",
            "additions": 1,
            "deletions": 0,
            "mergeability": "unknown",
            "createdAt": "2026-11-01T00:00:00Z",
            "updatedAt": "2026-11-01T00:00:00Z"
        }))
        .unwrap();
        item.review_decision = review;
        item.ci.state = ci;
        item.mergeability = mergeability;
        item
    }

    use ChangeRequestMergeability as M;
    use ChangeRequestReviewDecision as R;

    #[test]
    fn ranks_follow_the_path_to_merging() {
        let ranked = [
            item(R::Approved, CiState::Passed, M::Mergeable),
            item(R::Approved, CiState::Pending, M::Mergeable),
            item(R::ReviewRequired, CiState::Passed, M::Mergeable),
            item(R::ReviewRequired, CiState::Pending, M::Mergeable),
            item(R::Approved, CiState::Failed, M::Mergeable),
            item(R::Approved, CiState::Passed, M::Conflicting),
        ]
        .map(|item| merge_readiness(&item));
        assert_eq!(
            ranked,
            [
                MergeReadiness::Ready,
                MergeReadiness::ApprovedChecksPending,
                MergeReadiness::AwaitingReview,
                MergeReadiness::Unsettled,
                MergeReadiness::Blocked,
                MergeReadiness::Conflicts,
            ]
        );
        assert!(ranked.windows(2).all(|pair| pair[0] > pair[1]));
        let mut draft = item(R::Approved, CiState::Passed, M::Mergeable);
        draft.is_draft = true;
        assert_eq!(merge_readiness(&draft), MergeReadiness::Draft);
        assert!(MergeReadiness::Draft < MergeReadiness::Conflicts);
        let mut merged = item(R::Approved, CiState::Passed, M::Mergeable);
        merged.state = ChangeRequestState::Merged;
        assert_eq!(merge_readiness(&merged), MergeReadiness::NotOpen);
    }

    #[test]
    fn unknown_facts_sit_in_the_middle_and_never_count_as_ready() {
        for unknown in [
            item(R::Approved, CiState::Passed, M::Unknown),
            item(R::Approved, CiState::Unknown, M::Mergeable),
            item(R::Unknown, CiState::Unknown, M::Unknown),
            item(R::Unknown, CiState::Pending, M::Mergeable),
            item(R::Unknown, CiState::Passed, M::Unknown),
            item(R::Approved, CiState::Pending, M::Unknown),
        ] {
            assert_eq!(merge_readiness(&unknown), MergeReadiness::Unsettled);
        }
        // A known blocker still outranks a missing fact.
        assert_eq!(
            merge_readiness(&item(R::ChangesRequested, CiState::Unknown, M::Unknown)),
            MergeReadiness::Blocked
        );
        assert_eq!(
            merge_readiness(&item(R::Unknown, CiState::Unknown, M::Conflicting)),
            MergeReadiness::Conflicts
        );
    }

    /// A repository without required reviews reports no decision on any pull
    /// request: passed checks must still rank above running ones there, and
    /// below a pull request with a known review state.
    #[test]
    fn without_a_review_decision_passed_checks_rank_above_running_ones() {
        let passed = merge_readiness(&item(R::Unknown, CiState::Passed, M::Mergeable));
        let pending = merge_readiness(&item(R::Unknown, CiState::Pending, M::Mergeable));
        assert_eq!(passed, MergeReadiness::ChecksPassedNoReviewDecision);
        assert_eq!(pending, MergeReadiness::Unsettled);
        assert!(passed > pending);
        assert!(
            passed < merge_readiness(&item(R::ReviewRequired, CiState::Passed, M::Mergeable))
        );
        assert_eq!(
            merge_readiness(&item(R::Unknown, CiState::NoChecks, M::Mergeable)),
            MergeReadiness::ChecksPassedNoReviewDecision
        );
    }

    #[test]
    fn skipped_or_no_checks_do_not_hold_a_pull_request_back() {
        for ci in [CiState::Skipped, CiState::NoChecks] {
            assert_eq!(
                merge_readiness(&item(R::Approved, ci, M::Mergeable)),
                MergeReadiness::Ready
            );
        }
    }
}
