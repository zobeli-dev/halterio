//! Merging a pull request from the detail view (DAN-106): the methods the
//! repository allows, whether the viewer may merge, and whether GitHub would
//! merge it now. The engine reads these beside the pull request's checks;
//! the merge itself is pinned to the head commit the viewer saw.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MergeMethod {
    Squash,
    Merge,
    Rebase,
}

impl MergeMethod {
    /// GitHub's `PullRequestMergeMethod` value.
    pub fn from_github(value: &str) -> Option<Self> {
        match value {
            "SQUASH" => Some(Self::Squash),
            "MERGE" => Some(Self::Merge),
            "REBASE" => Some(Self::Rebase),
            _ => None,
        }
    }

    /// The `gh pr merge` flag.
    pub fn flag(self) -> &'static str {
        match self {
            Self::Squash => "--squash",
            Self::Merge => "--merge",
            Self::Rebase => "--rebase",
        }
    }

    /// GitHub's own button words.
    pub fn label(self) -> &'static str {
        match self {
            Self::Squash => "Squash and merge",
            Self::Merge => "Create a merge commit",
            Self::Rebase => "Rebase and merge",
        }
    }
}

/// What merging needs from GitHub. Absent from older engines and when the
/// metadata couldn't be read; then the view offers no merge.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ChangeRequestMerge {
    /// The methods the repository allows, GitHub's default for the viewer
    /// first.
    pub methods: Vec<MergeMethod>,
    /// GitHub's `mergeStateStatus`: CLEAN, UNSTABLE, HAS_HOOKS, BLOCKED,
    /// BEHIND, DIRTY, DRAFT or UNKNOWN.
    pub state: String,
    /// The viewer has write access (or more) to the repository.
    pub viewer_can_merge: bool,
    /// The base branch merges through a merge queue: `gh pr merge` would
    /// queue it, not merge it, so Halterio leaves that to GitHub.
    pub merge_queue: bool,
    /// It's in the merge queue already.
    pub queued: bool,
}

impl ChangeRequestMerge {
    /// `Ok(note)` when GitHub would merge it now (with a note for failing
    /// non-required checks); `Err(reason)` when it wouldn't, in words.
    pub fn readiness(&self) -> Result<Option<&'static str>, &'static str> {
        if self.queued {
            return Err("It’s in the merge queue. GitHub merges it when its turn comes.");
        }
        if self.merge_queue {
            return Err("This branch merges through a merge queue. Add it to the queue on GitHub.");
        }
        match self.state.as_str() {
            "CLEAN" | "HAS_HOOKS" => Ok(None),
            "UNSTABLE" => Ok(Some(
                "Some checks failed or are still running. GitHub allows merging anyway.",
            )),
            "BLOCKED" => {
                Err("GitHub blocks merging until the branch’s required reviews and checks pass.")
            }
            "BEHIND" => Err("The branch is behind its base. Update it on GitHub first."),
            "DIRTY" => Err("It has merge conflicts. Resolve them first."),
            "DRAFT" => Err("It’s a draft. Mark it ready for review first."),
            _ => Err("GitHub is still checking whether it can be merged. Refresh in a minute."),
        }
    }
}

/// GitHub's repository permissions that may merge.
pub fn permission_can_merge(permission: &str) -> bool {
    matches!(permission, "ADMIN" | "MAINTAIN" | "WRITE")
}

/// The allowed methods in GitHub's order, its default for the viewer first.
pub fn allowed_methods(
    merge: bool,
    squash: bool,
    rebase: bool,
    default: Option<MergeMethod>,
) -> Vec<MergeMethod> {
    let mut methods: Vec<MergeMethod> = [
        (merge, MergeMethod::Merge),
        (squash, MergeMethod::Squash),
        (rebase, MergeMethod::Rebase),
    ]
    .into_iter()
    .filter_map(|(allowed, method)| allowed.then_some(method))
    .collect();
    if let Some(default) = default
        && let Some(index) = methods.iter().position(|method| *method == default)
    {
        methods[..=index].rotate_right(1);
    }
    methods
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_method_leads_and_disallowed_methods_are_left_out() {
        assert_eq!(
            allowed_methods(true, true, true, Some(MergeMethod::Squash)),
            [MergeMethod::Squash, MergeMethod::Merge, MergeMethod::Rebase]
        );
        assert_eq!(
            allowed_methods(true, false, true, Some(MergeMethod::Rebase)),
            [MergeMethod::Rebase, MergeMethod::Merge]
        );
        // A default the repository no longer allows changes nothing.
        assert_eq!(
            allowed_methods(false, true, false, Some(MergeMethod::Merge)),
            [MergeMethod::Squash]
        );
        assert!(permission_can_merge("WRITE") && !permission_can_merge("TRIAGE"));
    }

    #[test]
    fn readiness_follows_github_merge_state() {
        let merge = |state: &str| ChangeRequestMerge {
            methods: vec![MergeMethod::Squash],
            state: state.into(),
            viewer_can_merge: true,
            ..Default::default()
        };
        assert_eq!(merge("CLEAN").readiness(), Ok(None));
        assert!(matches!(merge("UNSTABLE").readiness(), Ok(Some(_))));
        for blocked in ["BLOCKED", "BEHIND", "DIRTY", "DRAFT", "UNKNOWN", ""] {
            assert!(merge(blocked).readiness().is_err(), "{blocked}");
        }
        // A merge queue: `gh pr merge` would only queue it.
        let queue = ChangeRequestMerge {
            merge_queue: true,
            ..merge("CLEAN")
        };
        assert!(queue.readiness().unwrap_err().contains("merge queue"));
        let wire: ChangeRequestMerge =
            serde_json::from_value(serde_json::json!({"methods": ["squash", "rebase"]})).unwrap();
        assert_eq!(wire.methods, [MergeMethod::Squash, MergeMethod::Rebase]);
    }
}
