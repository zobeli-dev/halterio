//! Canned pull requests for `pull-request-fixture --canned`: the `gh` shim
//! answers for `acme/storefront` from files written here, so the detail
//! view can be shot without access to a real repository.
//!
//! - #57 has an Enterprise Managed User author (`jane-doe_acme`), a regular human
//!   commenter (`octocat`) and a GitHub App bot (`snyk-io-eu`) whose comment
//!   holds Snyk's results table, with images only in the header row and
//!   `:shortcode:` emoji. GitHub reports no review decision for it, as for a
//!   branch that doesn't require reviews.
//! - #58 is still being computed on GitHub's side: mergeability unknown and
//!   no check rollup, so its assessment is incomplete.
//!
//! `--canned-board` lists eight more made-up pull requests instead, one for
//! each step on the way to merging, for the board's sort (T20).
//!
//! Avatars are real: octocat and the bot carry the `avatarUrl` GitHub's API
//! returns; the EMU author has none, so the view falls back to its login.
//! #57's description ends with Blacksmith's banner from another host, which
//! loads through GitHub's image proxy like on github.com. #57 can be merged
//! (squash or merge commit); #58's merge state isn't known yet.
use serde_json::{Value, json};
use std::path::Path;

pub const REPOSITORY: &str = "acme/storefront";
pub const SNYK: u64 = 57;
pub const INCOMPLETE: u64 = 58;

const HEAD_57: &str = "d1d15b8c0ffee0ddba11ad5eedfacade5ca1ab1e";
const HEAD_58: &str = "58e5a7b1d0c4f2a9e6b3c8d7f1a2b3c4d5e6f7a8";
const OCTOCAT_AVATAR: &str = "https://avatars.githubusercontent.com/u/583231?s=64&v=4";
const SNYK_AVATAR: &str = "https://avatars.githubusercontent.com/in/647416?s=64&v=4";

/// Snyk's comment as its GitHub App posts it (organisation links replaced).
const SNYK_COMMENT: &str = "### :white_check_mark: **Snyk checks have passed. No issues have been found so far.**\n\n| Status | Scan Engine | ![](https://res.cloudinary.com/snyk/image/upload/r-d/scm-platform/snyk-pull-requests/severity-critical.svg) Critical | ![](https://res.cloudinary.com/snyk/image/upload/r-d/scm-platform/snyk-pull-requests/severity-high.svg) High | ![](https://res.cloudinary.com/snyk/image/upload/r-d/scm-platform/snyk-pull-requests/severity-medium.svg) Medium | ![](https://res.cloudinary.com/snyk/image/upload/r-d/scm-platform/snyk-pull-requests/severity-low.svg) Low | Total (0) |\n|---|---|---|---|---|---|---|\n| :white_check_mark: | Open Source Security| 0 | 0 | 0 | 0 | [ 0 issues](https://app.eu.snyk.io/org/acme/pr-checks/1?source=prChecksComment) |\n| :white_check_mark: | Licenses| 0 | 0 | 0 | 0 | [ 0 issues](https://app.eu.snyk.io/org/acme/pr-checks/1/license?source=prChecksComment) |\n\n:computer: Catch issues earlier using the plugins for [VS Code](https://marketplace.visualstudio.com/items?itemName=snyk-security.snyk-vulnerability-scanner), [JetBrains IDEs](https://plugins.jetbrains.com/plugin/10972-snyk-security), [Visual Studio](https://marketplace.visualstudio.com/items?itemName=snyk-security.snyk-vulnerability-scanner-vs-2022), and [Eclipse](https://marketplace.eclipse.org/content/snyk-security#external-install-button).";

const BODY_57: &str = "The Harbor theme turns primary buttons grey.\n\n## Why\n\nThe Harbor theme stores `#33404A` as its primary so the sidebar is dark. `themeTokens` used the theme primary to override every `--color-primary-*` token, so primary controls turned grey.\n\n## What\n\n- When the theme primary is the neutral `#33404A`, no primary overrides are written.\n- Themes with any other primary are unchanged.\n\n<!-- codesmith:footer -->\n---\n<a href=\"https://blacksmith.sh/codesmith\"><picture><source media=\"(prefers-color-scheme: dark)\" srcset=\"https://pr-comments-assets.blacksmith.sh/codesmith/autofix-with-codesmith-dark.svg\"><img alt=\"Autofix with [code]smith\" src=\"https://pr-comments-assets.blacksmith.sh/codesmith/autofix-with-codesmith-dark-3x.png\" width=\"190\" height=\"28\"></picture></a>";

/// GitHub's image proxy address for Blacksmith's banner, as GitHub rendered
/// it on a real pull request (camo addresses are signed by GitHub).
const BANNER: &str =
    "https://pr-comments-assets.blacksmith.sh/codesmith/autofix-with-codesmith-dark-3x.png";
const BANNER_CAMO: &str = "https://camo.githubusercontent.com/33b6f70f3541c4e93f4503d29cbfec051fa1b040d8e0ae9313a51c4ece44a627/68747470733a2f2f70722d636f6d6d656e74732d6173736574732e626c61636b736d6974682e73682f636f6465736d6974682f6175746f6669782d776974682d636f6465736d6974682d6461726b2d33782e706e67";

const BODY_58: &str = "Explains how the Harbor palette maps onto the primary tokens. Docs only.";

fn url(number: u64) -> String {
    format!("https://github.com/{REPOSITORY}/pull/{number}")
}

fn status(context: &str, state: &str) -> Value {
    json!({"__typename": "StatusContext", "context": context, "state": state, "targetUrl": "https://app.eu.snyk.io/org/acme"})
}

fn view_57() -> Value {
    json!({
        "title": "fix(theme): keep primary tokens for the Harbor theme (#51)",
        "body": BODY_57,
        "url": url(SNYK),
        "number": SNYK,
        "author": {"id": "U_kgDOEMU", "is_bot": false, "login": "jane-doe_acme"},
        "baseRefName": "main",
        "baseRefOid": "0123456789abcdef0123456789abcdef01234567",
        "headRefName": "fix/harbor-primary-tokens",
        "headRefOid": HEAD_57,
        "state": "OPEN",
        "isDraft": false,
        "reviewDecision": "",
        "mergeable": "MERGEABLE",
        "additions": 28,
        "deletions": 1,
        "changedFiles": 2,
        "comments": [
            {
                "id": "IC_snyk",
                "author": {"login": "snyk-io-eu"},
                "authorAssociation": "NONE",
                "body": SNYK_COMMENT,
                "createdAt": "2026-11-16T12:58:00Z",
                "url": format!("{}#issuecomment-1", url(SNYK)),
                "viewerDidAuthor": false
            },
            {
                "id": "IC_octocat",
                "author": {"login": "octocat"},
                "authorAssociation": "MEMBER",
                "body": "Thanks! I’ll take a look once the build finishes :+1:",
                "createdAt": "2026-11-16T13:02:00Z",
                "url": format!("{}#issuecomment-2", url(SNYK)),
                "viewerDidAuthor": false
            }
        ],
        "reviews": [],
        "files": [
            {"path": "src/theme/tokens.ts", "additions": 24, "deletions": 1},
            {"path": "src/theme/tokens.spec.ts", "additions": 4, "deletions": 0}
        ],
        "statusCheckRollup": [
            {"__typename": "CheckRun", "name": "storefront / Build / Validate", "status": "IN_PROGRESS", "conclusion": ""},
            {"__typename": "StatusContext", "context": "license/snyk (GitHub Processes)", "state": "SUCCESS"},
            {"__typename": "StatusContext", "context": "security/snyk (GitHub Processes)", "state": "SUCCESS"}
        ]
    })
}

fn view_58() -> Value {
    json!({
        "title": "docs: explain the Harbor palette",
        "body": BODY_58,
        "url": url(INCOMPLETE),
        "number": INCOMPLETE,
        "author": {"id": "U_kgDOOcto", "is_bot": false, "login": "octocat"},
        "baseRefName": "main",
        "baseRefOid": "0123456789abcdef0123456789abcdef01234567",
        "headRefName": "docs/harbor-palette",
        "headRefOid": HEAD_58,
        "state": "OPEN",
        "isDraft": false,
        "reviewDecision": "REVIEW_REQUIRED",
        "mergeable": "UNKNOWN",
        "additions": 12,
        "deletions": 0,
        "changedFiles": 1,
        "comments": [],
        "reviews": [],
        "files": [{"path": "docs/theme.md", "additions": 12, "deletions": 0}]
    })
}

/// The pull request's `GITHUB_PR_METADATA_QUERY` answer.
fn metadata(number: u64) -> Value {
    let pull_request = if number == SNYK {
        json!({
            "headRefOid": HEAD_57,
            "viewerDidAuthor": false,
            "viewerLatestReviewRequest": null,
            "reviewRequests": {"nodes": [], "pageInfo": {"hasNextPage": false}},
            "statusCheckRollup": {
                "commit": {"oid": HEAD_57},
                "state": "PENDING",
                "contexts": {
                    "nodes": [
                        {"name": "storefront / Build / Validate", "status": "IN_PROGRESS", "conclusion": null, "detailsUrl": "https://dev.azure.com/acme/build/1"},
                        status("license/snyk (GitHub Processes)", "SUCCESS"),
                        status("security/snyk (GitHub Processes)", "SUCCESS")
                    ],
                    "totalCount": 3,
                    "checkRunCountsByState": [{"state": "IN_PROGRESS", "count": 1}],
                    "statusContextCountsByState": [{"state": "SUCCESS", "count": 2}]
                }
            },
            // The EMU author has no avatar here: the view falls back to its login.
            "avatarAuthor": {"login": "jane-doe_acme"},
            "avatarComments": {"nodes": [
                {"author": {"login": "snyk-io-eu", "avatarUrl": SNYK_AVATAR}},
                {"author": {"login": "octocat", "avatarUrl": OCTOCAT_AVATAR}}
            ]},
            "avatarReviews": {"nodes": []}
        })
    } else {
        // No `statusCheckRollup`: GitHub hasn't reported CI for this head yet.
        json!({
            "headRefOid": HEAD_58,
            "viewerDidAuthor": false,
            "viewerLatestReviewRequest": null,
            "reviewRequests": {"nodes": [], "pageInfo": {"hasNextPage": false}},
            "avatarAuthor": {"login": "octocat", "avatarUrl": OCTOCAT_AVATAR},
            "avatarComments": {"nodes": []},
            "avatarReviews": {"nodes": []}
        })
    };
    let mut pull_request = pull_request;
    // #57 can merge with a check still running; #58's state isn't known yet.
    pull_request["mergeStateStatus"] = json!(if number == SNYK {
        "UNSTABLE"
    } else {
        "UNKNOWN"
    });
    json!({"data": {"viewer": {"login": "octocat"}, "repository": {
        "viewerPermission": "WRITE",
        "mergeCommitAllowed": true,
        "squashMergeAllowed": true,
        "rebaseMergeAllowed": false,
        "viewerDefaultMergeMethod": "SQUASH",
        "pullRequest": pull_request
    }}})
}

/// The board's search page: both pull requests, newest first.
fn search() -> Value {
    let node = |number: u64,
                title: &str,
                author: Value,
                head: &str,
                mergeable: &str,
                review: Value,
                rollup: Value,
                updated: &str| {
        json!({
            "author": author,
            "headRefOid": head,
            "viewerDidAuthor": false,
            "viewerLatestReviewRequest": null,
            "reviewRequests": {"nodes": [], "pageInfo": {"hasNextPage": false}},
            "statusCheckRollup": rollup,
            "number": number,
            "title": title,
            "url": url(number),
            "state": "OPEN",
            "isDraft": false,
            "mergeable": mergeable,
            "reviewDecision": review,
            "createdAt": "2026-11-16T12:00:00Z",
            "updatedAt": updated,
            "additions": 28,
            "deletions": 1,
            "repository": {"nameWithOwner": REPOSITORY}
        })
    };
    json!({"data": {
        "repository": {"nameWithOwner": REPOSITORY},
        "search": {
            "issueCount": 2,
            "pageInfo": {"hasNextPage": false, "endCursor": null},
            "nodes": [
                node(SNYK, "fix(theme): keep primary tokens for the Harbor theme (#51)",
                    json!({"login": "jane-doe_acme"}), HEAD_57, "MERGEABLE", Value::Null,
                    json!({"commit": {"oid": HEAD_57}, "state": "PENDING", "contexts": {"totalCount": 3, "checkRunCountsByState": [{"state": "IN_PROGRESS", "count": 1}], "statusContextCountsByState": [{"state": "SUCCESS", "count": 2}]}}),
                    "2026-11-16T13:02:00Z"),
                node(INCOMPLETE, "docs: explain the Harbor palette",
                    json!({"login": "octocat", "avatarUrl": OCTOCAT_AVATAR}), HEAD_58, "UNKNOWN", json!("REVIEW_REQUIRED"),
                    Value::Null, "2026-11-16T12:40:00Z"),
            ]
        }
    }})
}

/// The board's search page for `--canned-board`: one pull request per
/// readiness step, listed newest first so "Recently updated" mixes them.
fn board_search() -> Value {
    let node = |number: u64,
                title: &str,
                draft: bool,
                mergeable: &str,
                review: Value,
                ci: Option<&str>,
                updated: &str| {
        let head = format!("{:0<40}", format!("{number}c0ffee"));
        let rollup = match ci {
            Some(state) => {
                json!({"commit": {"oid": head}, "state": state, "contexts": {"totalCount": 3, "checkRunCountsByState": [], "statusContextCountsByState": []}})
            }
            None => Value::Null,
        };
        json!({
            "author": {"login": "octocat", "avatarUrl": OCTOCAT_AVATAR},
            "headRefOid": head,
            "viewerDidAuthor": true,
            "viewerLatestReviewRequest": null,
            "reviewRequests": {"nodes": [], "pageInfo": {"hasNextPage": false}},
            "statusCheckRollup": rollup,
            "number": number,
            "title": title,
            "url": url(number),
            "state": "OPEN",
            "isDraft": draft,
            "mergeable": mergeable,
            "reviewDecision": review,
            "createdAt": "2026-11-10T12:00:00Z",
            "updatedAt": updated,
            "additions": 12 * number,
            "deletions": number,
            "repository": {"nameWithOwner": REPOSITORY}
        })
    };
    let approved = json!("APPROVED");
    let required = json!("REVIEW_REQUIRED");
    let changes = json!("CHANGES_REQUESTED");
    json!({"data": {
        "repository": {"nameWithOwner": REPOSITORY},
        "search": {
            "issueCount": 8,
            "pageInfo": {"hasNextPage": false, "endCursor": null},
            "nodes": [
                node(61, "feat(nav): collapse the sidebar on narrow screens", true, "MERGEABLE", required.clone(), Some("SUCCESS"), "2026-11-19T16:00:00Z"),
                node(62, "fix(theme): keep contrast on disabled buttons", false, "CONFLICTING", approved.clone(), Some("SUCCESS"), "2026-11-19T15:00:00Z"),
                node(63, "chore(deps): bump the date library", false, "MERGEABLE", approved.clone(), Some("FAILURE"), "2026-11-19T14:00:00Z"),
                node(64, "docs: describe the release checklist", false, "UNKNOWN", Value::Null, None, "2026-11-19T13:00:00Z"),
                node(65, "feat(search): highlight matches in results", false, "MERGEABLE", required, Some("SUCCESS"), "2026-11-19T12:00:00Z"),
                node(66, "fix(forms): keep focus after validation", false, "MERGEABLE", approved.clone(), Some("PENDING"), "2026-11-19T11:00:00Z"),
                node(67, "refactor(api): share the retry helper", false, "MERGEABLE", changes, Some("SUCCESS"), "2026-11-19T10:00:00Z"),
                node(68, "fix(login): remember the last account", false, "MERGEABLE", approved, Some("SUCCESS"), "2026-11-19T09:00:00Z"),
            ]
        }
    }})
}

const DIFF_57: &str = "diff --git a/src/theme/tokens.ts b/src/theme/tokens.ts\n--- a/src/theme/tokens.ts\n+++ b/src/theme/tokens.ts\n@@ -1,3 +1,4 @@\n+const NEUTRAL = '#33404a';\n export function themeTokens(theme) {\n-  return primaryOverrides(theme.primary);\n+  return theme.primary.toLowerCase() === NEUTRAL ? {} : primaryOverrides(theme.primary);\n }\ndiff --git a/src/theme/tokens.spec.ts b/src/theme/tokens.spec.ts\n--- a/src/theme/tokens.spec.ts\n+++ b/src/theme/tokens.spec.ts\n@@ -1,1 +1,2 @@\n+it('keeps defaults for the neutral primary', () => expect(themeTokens({ primary: '#33404A' })).toEqual({}));\n";
const DIFF_58: &str = "diff --git a/docs/theme.md b/docs/theme.md\n--- a/docs/theme.md\n+++ b/docs/theme.md\n@@ -1,1 +1,2 @@\n+The Harbor palette keeps the primary tokens.\n";

/// Write the canned answers and return the shim's `case` arms. Each arm
/// prints a file; anything else goes to the real `gh`.
pub fn install(dir: &Path, board: bool) -> anyhow::Result<String> {
    std::fs::create_dir_all(dir)?;
    let write = |name: &str, text: String| std::fs::write(dir.join(name), text);
    write("view-57.json", view_57().to_string())?;
    write("view-58.json", view_58().to_string())?;
    write("meta-57.json", metadata(SNYK).to_string())?;
    write("meta-58.json", metadata(INCOMPLETE).to_string())?;
    write(
        "search.json",
        if board { board_search() } else { search() }.to_string(),
    )?;
    write("diff-57.txt", DIFF_57.into())?;
    write("diff-58.txt", DIFF_58.into())?;
    write(
        "repository.json",
        json!({"data": {"repository": {"nameWithOwner": REPOSITORY}}}).to_string(),
    )?;
    write(
        "rendered.json",
        json!({"data": {"repository": {"pullRequest": {"bodyHTML": format!(
            "<p><a href=\"https://blacksmith.sh/codesmith\"><img alt=\"Autofix with [code]smith\" src=\"{BANNER_CAMO}\" width=\"190\" height=\"28\" data-canonical-src=\"{BANNER}\"></a></p>"
        )}}, "nodes": []}})
        .to_string(),
    )?;
    write(
        "threads.json",
        json!({"data": {"repository": {"pullRequest": {"reviewThreads": {"pageInfo": {"hasNextPage": false, "endCursor": null}, "nodes": []}}}}}).to_string(),
    )?;
    let d = dir.display();
    let pr = format!("https://github.com/{REPOSITORY}/pull/");
    let (owner, name) = REPOSITORY.split_once('/').unwrap();
    Ok(format!(
        r#"for last; do :; done
case "$*" in
  "pr view {pr}"*) n="${{3##*/}}"; exec cat '{d}'/view-"$n".json ;;
  "pr diff {pr}"*) n="${{3##*/}}"; exec cat '{d}'/diff-"$n".txt ;;
  "api graphql -f query="*"search("*"owner={owner} -f name={name} "*) exec cat '{d}'/search.json ;;
  "api graphql -f query="*viewerDidAuthor*"owner={owner} -f name={name} -F number="*) exec cat '{d}'/meta-"${{last#number=}}".json ;;
  "api graphql -f query="*nameWithOwner*"owner={owner} -f name={name}") exec cat '{d}'/repository.json ;;
  "api graphql --input -")
    input="$(cat)"
    case "$input" in
      *bodyHTML*'"owner":"{owner}"'*|*'"owner":"{owner}"'*bodyHTML*) exec cat '{d}'/rendered.json ;;
      *'"owner":"{owner}"'*'"name":"{name}"'*|*'"name":"{name}"'*'"owner":"{owner}"'*) exec cat '{d}'/threads.json ;;
    esac
    printf '%s' "$input" | "$REAL_GH" "$@"; exit $? ;;
esac
"#
    ))
}
