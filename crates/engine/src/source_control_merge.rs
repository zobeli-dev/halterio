//! Merging a pull request, and loading its outside images through GitHub's
//! image proxy (DAN-106).
use super::*;
use halterio_proto::change_request_merge::MergeMethod;
use serde_json::{Value, json};

/// Why a merge didn't happen.
#[derive(Debug)]
pub enum MergeError {
    /// GitHub refused it; the reason, in words for people.
    Refused(&'static str),
    Request(ChangeRequestError),
}

/// The account relay (web app, phones) never merges: a merge runs with this
/// computer's GitHub account, from this computer only.
pub fn refuse_merge_over_relay(
    inner: std::sync::Arc<dyn halterio_rpc::RpcService>,
) -> std::sync::Arc<dyn halterio_rpc::RpcService> {
    struct LocalOnly(std::sync::Arc<dyn halterio_rpc::RpcService>);

    #[async_trait::async_trait]
    impl halterio_rpc::RpcService for LocalOnly {
        async fn handle(
            &self,
            method: &str,
            params: Value,
        ) -> Result<halterio_rpc::RpcReply, halterio_rpc::RpcError> {
            if method == halterio_rpc::methods::MERGE_CHANGE_REQUEST {
                return Err(halterio_rpc::RpcError::Failed(
                    "Merging is only available on the device itself.".into(),
                ));
            }
            self.0.handle(method, params).await
        }
    }

    std::sync::Arc::new(LocalOnly(inner))
}

/// Bodies whose rendering is read for proxied images, at most, per pull
/// request, in requests of this many.
const PROXY_NODES: usize = 200;
const PROXY_BATCH: usize = 50;

impl GitHubCli {
    /// Merge with `method`, only while `head` is still the pull request's
    /// head commit, so new commits are never merged unseen. Never retried.
    pub async fn merge(
        &self,
        url: &str,
        method: MergeMethod,
        head: &str,
    ) -> Result<(), MergeError> {
        let url = validated_pull_request_url(url).map_err(MergeError::Request)?;
        if !halterio_proto::change_request_assessment::valid_head_oid(head) {
            return Err(MergeError::Request(ChangeRequestError::Decode));
        }
        let output = self
            .runner
            .run(ProcessRequest {
                args: vec![
                    "pr".into(),
                    "merge".into(),
                    url.clone(),
                    method.flag().into(),
                    "--match-head-commit".into(),
                    head.into(),
                ],
                timeout: Duration::from_secs(60),
                ..github_request()
            })
            .await;
        // Whatever happened, a timeout included, the cached detail may be
        // out of date now.
        let key = format!("false:{url}:");
        let mut cache = self.pr_cache.lock().await;
        cache.entries.retain(|entry| !entry.0.starts_with(&key));
        cache.in_flight.retain(|entry, _| !entry.starts_with(&key));
        drop(cache);
        let output = output.map_err(|error| MergeError::Request(classify_run_error(error)))?;
        if output.success {
            return Ok(());
        }
        match merge_refusal(&output.stderr) {
            Some(Ok(())) => Ok(()),
            Some(Err(reason)) => Err(MergeError::Refused(reason)),
            None => Err(MergeError::Request(classify_github_failure(&output.stderr))),
        }
    }

    /// Outside images in the description and comments, mapped to the
    /// `camo.githubusercontent.com` address GitHub renders them with. Only
    /// bodies that hold an image are read. Best effort: empty on any failure.
    pub(super) async fn fetch_image_proxies(
        &self,
        detail: &halterio_proto::ChangeRequestDetail,
    ) -> std::collections::BTreeMap<String, String> {
        let mut proxies = std::collections::BTreeMap::new();
        let Some((owner, name, number)) = pull_request_parts(&detail.url) else {
            return proxies;
        };
        let ids: Vec<&str> = detail
            .activity_comments()
            .filter(|comment| has_image(&comment.body) && !comment.id.is_empty())
            .map(|comment| comment.id.as_str())
            .take(PROXY_NODES)
            .collect();
        let with_body = has_image(&detail.body);
        if ids.is_empty() && !with_body {
            return proxies;
        }
        let query = "query($owner: String!, $name: String!, $number: Int!, $ids: [ID!]!, $body: Boolean!) { repository(owner: $owner, name: $name) { pullRequest(number: $number) { bodyHTML @include(if: $body) } } nodes(ids: $ids) { ... on IssueComment { bodyHTML } ... on PullRequestReview { bodyHTML } ... on PullRequestReviewComment { bodyHTML } } }";
        let mut batches: Vec<&[&str]> = ids.chunks(PROXY_BATCH).collect();
        if batches.is_empty() {
            batches.push(&[]);
        }
        for (index, batch) in batches.into_iter().enumerate() {
            let body = with_body && index == 0;
            let variables = json!({
                "owner": owner, "name": name, "number": number, "ids": batch, "body": body,
            });
            // One unreadable comment fails only its own batch.
            let Some(value) = self.graphql(query, variables).await else {
                continue;
            };
            let html = value["data"]["repository"]["pullRequest"]["bodyHTML"]
                .as_str()
                .into_iter()
                .chain(
                    value["data"]["nodes"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|node| node["bodyHTML"].as_str()),
                );
            for html in html {
                proxies.extend(proxied_images(html));
            }
        }
        proxies
    }

    async fn graphql(&self, query: &str, variables: Value) -> Option<Value> {
        let output = self
            .runner
            .run(ProcessRequest {
                args: vec!["api".into(), "graphql".into(), "--input".into(), "-".into()],
                stdin: Some(
                    serde_json::to_vec(&json!({"query": query, "variables": variables})).ok()?,
                ),
                ..github_request()
            })
            .await
            .ok()?;
        // `gh` exits non-zero when the reply carries `errors` (a deleted
        // comment's id, say); the `data` beside them is still good.
        if output.stdout_truncated {
            return None;
        }
        let value: Value = serde_json::from_slice(&output.stdout).ok()?;
        value
            .get("data")
            .is_some_and(|data| !data.is_null())
            .then_some(value)
    }
}

fn pull_request_parts(url: &str) -> Option<(String, String, u64)> {
    let url = validated_pull_request_url(url).ok()?;
    let parts: Vec<_> = url.split('/').collect();
    Some((
        parts.get(3)?.to_string(),
        parts.get(4)?.to_string(),
        parts.get(6)?.parse().ok()?,
    ))
}

fn has_image(body: &str) -> bool {
    body.contains("![") || body.to_ascii_lowercase().contains("<img")
}

/// `<img src="https://camo.githubusercontent.com/…" data-canonical-src="…">`
/// pairs in GitHub's rendered HTML: original address → proxy address.
fn proxied_images(html: &str) -> Vec<(String, String)> {
    let attribute = |tag: &str, name: &str| -> Option<String> {
        let needle = format!(" {name}=\"");
        let start = tag.find(&needle)? + needle.len();
        let end = tag[start..].find('"')? + start;
        Some(
            tag[start..end]
                .replace("&quot;", "\"")
                .replace("&#39;", "'")
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&amp;", "&"),
        )
    };
    let mut found = Vec::new();
    let mut rest = html;
    while let Some(start) = rest.find("<img") {
        let tag_end = rest[start..]
            .find('>')
            .map_or(rest.len(), |end| start + end);
        let tag = &rest[start..tag_end];
        if let (Some(source), Some(original)) =
            (attribute(tag, "src"), attribute(tag, "data-canonical-src"))
            && source.starts_with("https://camo.githubusercontent.com/")
            && (original.starts_with("https://") || original.starts_with("http://"))
        {
            found.push((original, source));
        }
        rest = &rest[tag_end..];
    }
    found
}

/// What `gh pr merge`'s error says: `Ok` when it was merged already,
/// `Err(reason)` for a refusal people can act on, `None` for anything else.
fn merge_refusal(stderr: &[u8]) -> Option<Result<(), &'static str>> {
    let text = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| text.contains(word));
    Some(if has(&["already merged"]) {
        Ok(())
    } else if has(&["unknown flag"]) {
        Err("Update GitHub CLI (gh) on this device, then try again.")
    } else if has(&["head branch was modified"]) {
        Err("The branch has new commits since you loaded it. Refresh and look at them first.")
    } else if has(&[
        "base branch policy",
        "required status check",
        "review is required",
        "approving review",
        "protected branch",
    ]) {
        Err(
            "GitHub’s branch rules don’t allow merging yet: required reviews or checks are missing.",
        )
    } else if has(&["not allowed", "are not enabled", "is not enabled"]) {
        Err("This repository doesn’t allow that merge method.")
    } else if has(&[
        "must have admin",
        "not authorized",
        "permission",
        "resource not accessible",
    ]) {
        Err("Your GitHub account can’t merge in this repository.")
    } else if has(&[
        "not mergeable",
        "merge conflict",
        "cannot be cleanly created",
    ]) {
        Err("GitHub can’t merge it as it is. Refresh to see why.")
    } else {
        return None;
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rendered_html_maps_outside_images_to_github_proxy() {
        let html = r#"<p><img src="https://camo.githubusercontent.com/040a/6874" alt="" data-canonical-src="https://res.cloudinary.com/snyk/severity-critical.svg?a=1&amp;b=2" style="max-width: 100%;"> Critical <img src="https://private-user-images.githubusercontent.com/1.png" alt="shot"><img src="https://evil.example/a.png" data-canonical-src="https://x.example/b.png"></p>"#;
        assert_eq!(
            proxied_images(html),
            [(
                "https://res.cloudinary.com/snyk/severity-critical.svg?a=1&b=2".to_owned(),
                "https://camo.githubusercontent.com/040a/6874".to_owned()
            )],
            "only GitHub's proxy is accepted as the source"
        );
        assert!(proxied_images("<img").is_empty());
        assert!(has_image("see ![](x)") && has_image("<IMG src=x>") && !has_image("text"));
    }

    #[test]
    fn merge_errors_read_as_reasons() {
        let reason = |text: &str| merge_refusal(text.as_bytes());
        assert_eq!(
            reason("! Pull request acme/a#1 was already merged"),
            Some(Ok(()))
        );
        assert!(matches!(
            reason("GraphQL: Head branch was modified. Review and try the merge again. (mergePullRequest)"),
            Some(Err(text)) if text.contains("new commits")
        ));
        assert!(matches!(
            reason("X Pull request acme/a#1 is not mergeable: the base branch policy prohibits the merge."),
            Some(Err(text)) if text.contains("branch rules")
        ));
        assert!(matches!(
            reason("X Pull request acme/a#1 is not mergeable: the merge commit cannot be cleanly created."),
            Some(Err(text)) if text.contains("can’t merge it")
        ));
        assert!(matches!(
            reason("GraphQL: Squash merges are not allowed on this repository. (mergePullRequest)"),
            Some(Err(text)) if text.contains("merge method")
        ));
        assert!(matches!(
            reason("unknown flag: --match-head-commit"),
            Some(Err(text)) if text.contains("Update GitHub CLI")
        ));
        assert_eq!(reason("HTTP 502: Bad Gateway"), None);
    }

    #[tokio::test]
    async fn merge_pins_the_head_and_never_retries() {
        use crate::source_control::tests::{FakeProcessRunner, command_failure, command_success};
        let head = "a".repeat(40);
        let runner = FakeProcessRunner::with_responses([
            command_success(""),
            command_failure("GraphQL: Head branch was modified. Review and try the merge again."),
        ]);
        let github = GitHubCli::with_runner(runner.clone());
        github
            .merge("https://github.com/a/b/pull/7", MergeMethod::Squash, &head)
            .await
            .unwrap();
        assert_eq!(
            runner.requests()[0].args,
            [
                "pr",
                "merge",
                "https://github.com/a/b/pull/7",
                "--squash",
                "--match-head-commit",
                head.as_str()
            ]
        );
        assert!(matches!(
            github
                .merge("https://github.com/a/b/pull/7", MergeMethod::Rebase, &head)
                .await,
            Err(MergeError::Refused(_))
        ));
        assert_eq!(runner.requests().len(), 2, "a refused merge isn't retried");
        assert!(
            github
                .merge("https://github.com/a/b/pull/7", MergeMethod::Merge, "main")
                .await
                .is_err(),
            "only a full commit id pins the head"
        );
        assert_eq!(runner.requests().len(), 2);
    }

    #[tokio::test]
    async fn detail_maps_comment_images_to_github_proxy() {
        use crate::source_control::tests::{FakeProcessRunner, command_success};
        let head = "a".repeat(40);
        let view = json!({"number": 57, "url": "https://github.com/a/b/pull/57", "title": "A PR",
        "body": "No images here", "headRefOid": head, "author": {"login": "octocat"},
        "comments": [
            {"id": "IC_1", "author": {"login": "snyk-io"}, "body": "| ![](https://res.cloudinary.com/c.svg) Critical |\n|---|"},
            {"id": "IC_2", "author": {"login": "octocat"}, "body": "No image"}
        ]});
        let metadata = json!({"data": {"viewer": {"login": "octocat"}, "repository": {
            "viewerPermission": "WRITE", "mergeCommitAllowed": true, "squashMergeAllowed": true,
            "rebaseMergeAllowed": false, "viewerDefaultMergeMethod": "SQUASH",
            "pullRequest": {"headRefOid": head, "mergeStateStatus": "CLEAN"}}}});
        let threads = json!({"data": {"repository": {"pullRequest": {"reviewThreads": {
            "pageInfo": {"hasNextPage": false, "endCursor": null}, "nodes": []}}}}});
        let rendered = json!({"data": {"repository": {"pullRequest": {}}, "nodes": [
            {"bodyHTML": "<table><tr><th><img src=\"https://camo.githubusercontent.com/sig/hex\" alt=\"\" data-canonical-src=\"https://res.cloudinary.com/c.svg\"> Critical</th></tr></table>"}
        ]}});
        let runner = FakeProcessRunner::with_responses([
            command_success(view.to_string()),
            command_success(metadata.to_string()),
            command_success(threads.to_string()),
            command_success(rendered.to_string()),
        ]);
        let detail = GitHubCli::with_runner(runner.clone())
            .detail("https://github.com/a/b/pull/57", false)
            .await
            .unwrap();
        assert_eq!(
            detail
                .image_proxies
                .get("https://res.cloudinary.com/c.svg")
                .map(String::as_str),
            Some("https://camo.githubusercontent.com/sig/hex")
        );
        let merge = detail.merge.expect("merge options");
        assert_eq!(merge.methods, [MergeMethod::Squash, MergeMethod::Merge]);
        assert_eq!(merge.state, "CLEAN");
        assert!(merge.viewer_can_merge);
        // Only the comment that holds an image is read, and not the body.
        let request: Value =
            serde_json::from_slice(runner.requests()[3].stdin.as_ref().unwrap()).unwrap();
        assert_eq!(request["variables"]["ids"], json!(["IC_1"]));
        assert_eq!(request["variables"]["body"], json!(false));
    }

    #[tokio::test]
    async fn the_relay_refuses_merges_and_passes_the_rest() {
        struct Echo;
        #[async_trait::async_trait]
        impl halterio_rpc::RpcService for Echo {
            async fn handle(
                &self,
                _: &str,
                _: Value,
            ) -> Result<halterio_rpc::RpcReply, halterio_rpc::RpcError> {
                halterio_rpc::RpcReply::value(&json!({}))
            }
        }
        let relay = refuse_merge_over_relay(std::sync::Arc::new(Echo));
        assert!(
            relay
                .handle(halterio_rpc::methods::MERGE_CHANGE_REQUEST, json!({}))
                .await
                .is_err()
        );
        assert!(
            relay
                .handle(halterio_rpc::methods::GET_CHANGE_REQUEST, json!({}))
                .await
                .is_ok()
        );
    }
}
